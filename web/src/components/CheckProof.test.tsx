// @vitest-environment happy-dom
// The proof for each "Done when" line in the review run (#736).
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CheckProof, PrProof, StepProof, WorkStep } from "../proto";
import { closePage, NOON, openPage, screen, type Page } from "../screen.testkit";

const S = NOON / 1000;
const HEAD = "9d03fa1cccc";
const run = (exit: number, output: string): StepProof => ({ is: "run", command: "cargo test", exit, output, ms: 38_000 });
const image = (name: string, label: string): StepProof => ({ is: "image", name, label });
const step = (id: number, more: Partial<WorkStep> = {}): WorkStep => ({ id, kind: "tests", by: "claude", at: S - 180, outcome: "done", commit: HEAD, ...more });
const check = (text: string, state: CheckProof["state"], says: string, steps?: number[]): CheckProof => ({ check: text, state, says, steps });

const FULL: PrProof = {
  item: 4,
  checks: [
    check("it saves", "holds", "tests passed", [1]),
    check("it says what's wrong", "failed", "tests failed, exited 101", [2]),
    check("esc leaves", "stale", "tests passed, on an older commit (41c9e02, the pull request is at 9d03fa1)", [3]),
    check("Save is on the right", "reported", "2 images, reported, not run by Valkyrie", [4]),
    check("keyboard alone", "none", "no proof"),
  ],
  loose: [5],
  loose_says: "build passed",
  steps: [
    step(1, { proof: [run(0, "6 passed")] }),
    step(2, { proof: [run(101, "one failed")] }),
    step(3, { proof: [run(0, "old pass")], commit: "41c9e02aaaa" }),
    step(4, { kind: "screenshots", proof: [image("4-1.png", "before"), image("4-2.png", "after")] }),
    step(5, { kind: "build", proof: [run(0, "built")] }),
  ],
};

let page: Page;
const url = "https://x/pull/41";
const pictures = vi.fn(async () => "data:image/png;base64,AA==");
async function open(proof?: PrProof) {
  vi.doMock("../lib/api", async (real) => ({ ...(await real<object>()), stepImage: pictures }));
  page = await openPage({ size: "phone" });
  const watched = { url, project: "/r", state: "green", detail: "green", read_at: 1, order: 1 };
  page.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [watched], on: true } as never;
  page.home.answers.review_pr = { t: "pr_review", review: { url, title: "Settings", watched, session: 1, files: [], omitted: 0, proof } } as never;
  page.home.answers.merge_pr = { t: "text", text: "merged" } as never;
  await page.push(page.home, { t: "queue", items: [], moves: [{ kind: "merge", text: "merge PR #41", what: "", door: { to: "pr", url }, from: [], last_ms: 1 }] } as never);
  const { ReviewRun } = await import("./ReviewRun");
  await page.show(<ReviewRun />);
  await page.pass();
}
const lines = () => [...document.querySelectorAll(".pr-proof li .pr-check")].map((e) => e.textContent);
const outputs = () => [...document.querySelectorAll("pre")].map((e) => e.textContent);

afterEach(() => {
  closePage();
  vi.doUnmock("../lib/api");
  pictures.mockClear();
});

describe("the proof for each Done when line", () => {
  it("says where each stands, above Merge, with a tick only for what passed on the latest commit", async () => {
    await open(FULL);
    expect(screen.getByRole("heading", { name: "Done when: 1 of 5 passed on the latest commit" })).toBeTruthy();
    expect(lines()).toEqual([
      "✓it savestests passedclaude · 3m ago · at 9d03fa1",
      "✗it says what's wrongtests failed, exited 101claude · 3m ago · at 9d03fa1",
      "!esc leavestests passed, on an older commit (41c9e02, the pull request is at 9d03fa1)claude · 3m ago",
      "·Save is on the right2 images, reported, not run by Valkyrieclaude · 3m ago · at 9d03fa1",
      "○keyboard aloneno proof",
    ]);
    expect(document.querySelectorAll(".pr-proof .work-step-mark.passed")).toHaveLength(1);
    const after = document.querySelector(".pr-proof")!.compareDocumentPosition(document.querySelector(".review-run-acts")!);
    expect(after & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("starts open on what failed and on images, and a tap opens or closes the rest", async () => {
    await open(FULL);
    expect(outputs()).toEqual(["one failed"]);
    expect(screen.getAllByRole("img").map((i) => i.getAttribute("alt"))).toEqual(["before", "after"]);
    await page.user.click(screen.getByRole("button", { name: "Enlarge before" }));
    expect(document.querySelectorAll("figure.big")).toHaveLength(1);
    await page.user.click(screen.getByRole("button", { name: /it saves/ }));
    await page.user.click(screen.getByRole("button", { name: /what's wrong/ }));
    expect(outputs()).toEqual(["6 passed"]);
    expect(screen.queryByRole("button", { name: /keyboard alone/ })).toBeNull();
  });

  it("shows what's tied to no line, its proof a tap away", async () => {
    await open(FULL);
    await page.user.click(screen.getByRole("button", { name: "Not tied to a line: build passed" }));
    await page.user.click(screen.getByRole("button", { name: /^Build passed/ }));
    expect(outputs()).toEqual(["one failed", "built"]);
  });

  it("shows a line's other records closed, but for their images", async () => {
    await open({
      item: 4,
      checks: [check("it saves", "holds", "tests passed", [3, 2, 1])],
      steps: [step(1, { proof: [run(101, "first try")], dirty: true }), step(2, { kind: "screenshots", proof: [image("2-1.png", "after")] }), step(3, { proof: [run(0, "6 passed")] })],
    });
    expect(outputs()).toEqual(["6 passed"]);
    expect(screen.getByRole("img", { name: "after" })).toBeTruthy();
    expect(page.text()).toContain("Tests failed, exited 101 claude · 3m ago · at 9d03fa1 · with uncommitted changes");
  });

  it("never holds a merge", async () => {
    await open({ item: 4, checks: [check("it saves", "failed", "tests failed, exited 1", [])], error: undefined });
    await page.click("Merge");
    expect(page.home.got("merge_pr")).toEqual([{ t: "merge_pr", url }]);
  });

  it("says when a change to its intent waits, and Merge stays (#746)", async () => {
    await open({ ...FULL, change_waits: true });
    expect(screen.getByText("A change to its intent waits on you. Merging ships it without that.")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /^Merge/ }).disabled).toBe(false);
  });

  it("says when it couldn't be read, or the lines aren't accepted, and the lines still show", async () => {
    await open({ item: 4, checks: [check("it saves", "none", "")], error: "gone", unaccepted: true });
    expect(page.text()).toContain("Couldn't read the proof: gone");
    expect(page.text()).toContain("You haven't accepted these lines.");
    expect(page.text()).not.toContain("passed on the latest commit");
    expect(lines()).toEqual(["○it saves"]);
  });

  it("isn't there for an item with no Done when list", async () => {
    await open();
    expect(document.querySelector(".pr-proof")).toBeNull();
    expect([...document.querySelector(".review-run-pr")!.children].map((e) => e.className || e.tagName)).toEqual(["review-run-name", "review-run-state", "muted", "review-run-acts"]);
  });
});
