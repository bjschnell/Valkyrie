// @vitest-environment happy-dom
// Reading what changed: one session's diff with its replies, and the review
// run, which merges the ready PRs one at a time.
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, openPage, pickWord, screen, type Page, type Size } from "../screen.testkit";

const file = (path: string, more: object = {}) => ({ path, status: "modified", added: 1, removed: 1, binary: false, cut: false, patch: "@@ -4,2 +4,2 @@ fn main\n same\n-old line\n+new line", ...more });
const diff = (files: object[], more: object = {}) => ({ root: "/r", branch: "fix-login", files, omitted: 0, ...more });

let page: Page;
const head = (name: string) => screen.getByRole("button", { name: new RegExp(`^[MADRU] ${name}`) });
const isOpen = (name: string) => head(name).getAttribute("aria-expanded");
const scrolled: string[] = [];
/** Which file's card was last brought into view. */
const watchScroll = () => {
  scrolled.length = 0;
  Element.prototype.scrollIntoView = function (this: Element) {
    scrolled.push(this.querySelector(".file-name")?.textContent ?? "");
  };
};

afterEach(closePage);

describe("a session's changes", () => {
  interface Setup {
    size?: Size;
    host?: string;
    body?: unknown;
    status?: number;
    info?: object;
  }
  const path = (host: string) => (host ? `/hosts/${host}/api/review/1` : "/api/review/1");
  async function open({ size = "wide", host = "", body = diff([file("src/a.ts"), file("b.md")]), status, info = {} }: Setup = {}) {
    page = await openPage({ size, box: host !== "" });
    watchScroll();
    (host ? page.box : page.home).answers.list = { t: "sessions", sessions: [agent(1, { name: "login", ...info })] };
    page.http[path(host)] = { status, body };
    await page.pass(5_000);
    const { ReviewView } = await import("./Review");
    await page.show(<ReviewView id={1} host={host} />);
  }
  const seen = () => page.home.got("mark_seen");

  it("are listed with their totals, each file's lines numbered", async () => {
    await open({ body: diff([file("src/a.ts", { added: 3 }), file("b.md")]) });
    expect(screen.getByRole("heading").textContent).toBe("Changes · login");
    expect(page.text()).toContain("fix-login2 files+4−2");
    expect(head("a.ts").textContent).toBe("Ma.ts src/+3−1");
    const lines = [...document.querySelectorAll(".file-card")][0].querySelectorAll(".drow");
    expect([...lines].map((l) => l.textContent)).toEqual(["fn main", "4same", "5old line", "5new line"]);
  });

  it("stay closed when read again after you closed them all", async () => {
    await open();
    await page.user.click(head("a.ts"));
    await page.user.click(head("b.md"));
    await page.press("r");
    expect(page.asked.filter((q) => q.path === path("")).length).toBe(2);
    expect([isOpen("a.ts"), isOpen("b.md")]).toEqual(["false", "false"]);
  });

  it("open until there's enough to read, and open or close with a tap", async () => {
    await open({ body: diff([file("a.ts", { added: 100 }), file("b.ts", { added: 80 }), file("c.ts")]) });
    expect([isOpen("a.ts"), isOpen("b.ts"), isOpen("c.ts")]).toEqual(["true", "false", "false"]);
    await page.user.click(head("a.ts"));
    await page.user.click(head("b.ts"));
    expect([isOpen("a.ts"), isOpen("b.ts")]).toEqual(["false", "true"]);
  });

  it("say why a file has no lines, or not all of them", async () => {
    await open({
      body: diff(
        [
          file("logo.png", { binary: true, patch: "" }),
          file("new.ts", { status: "renamed", from: "old.ts", patch: "" }),
          file("mode.sh", { patch: "" }),
          file("big.ts", { cut: true }),
        ],
        { omitted: 1 },
      ),
    });
    for (const t of ["Binary file.", "from old.ts", "Renamed, unchanged.", "No text changes.", "Cut here", "1 more file not shown"]) expect(page.text()).toContain(t);
  });

  it("say when there are none, or they can't be read", async () => {
    await open({ body: diff([]) });
    expect(page.text()).toContain("No changes since the last commit.");
    closePage();
    await open({ status: 400, body: "/tmp is not a git repository" });
    expect(page.text()).toContain("This session's folder isn't a git repository.");
    closePage();
    await open({ status: 500, body: "disk gone" });
    expect(page.text()).toContain("disk gone");
  });

  it("are read again with Refresh, keeping what you opened", async () => {
    await open();
    await page.user.click(head("a.ts"));
    page.http["/api/review/1"] = { body: diff([file("src/a.ts"), file("b.md"), file("c.md")]) };
    await page.click("Refresh");
    expect(page.text()).toContain("3 files");
    expect(isOpen("a.ts")).toBe("false");
  });

  it("read, take a finished session out of the queue, and no other", async () => {
    await open({ info: { status: { state: "review_ready", seen: false } } });
    expect(seen()).toMatchObject([{ session: 1 }]);
    closePage();
    await open({ info: { status: { state: "working", seen: false } } });
    expect(seen()).toEqual([]);
    closePage();
    await open({ info: { status: { state: "review_ready", seen: true } } });
    expect(seen()).toEqual([]);
  });

  it.each([
    ["Commit it", "Looks good. Commit these changes."],
    ["Run the tests", "Run the tests and fix anything that fails."],
    ["Explain", "Walk me through these changes and why you made them."],
  ])("%s goes to the agent, and back to its page", async (label, text) => {
    await open();
    await page.click(label);
    await page.pass(1_000);
    expect(page.home.typed(1)).toEqual([text, "\r"]);
    expect(page.toast()).toBe("Sent ✓");
    expect(page.hash()).toBe("#/s/1");
  });

  it("take a reply of your own: Enter sends with a keyboard, its button on a phone", async () => {
    await open();
    await page.press("i");
    await page.press("Smaller{Shift>}{Enter}{/Shift}please{Enter}");
    await page.pass(1_000);
    expect(page.home.typed(1)[0]).toBe("Smaller\rplease");
    closePage();
    await open({ size: "phone" });
    const box = screen.getByPlaceholderText<HTMLTextAreaElement>("Ask for changes");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Send" }).disabled).toBe(true);
    await page.user.click(box);
    await page.press("a{Enter}b");
    expect(page.home.typed(1)).toEqual([]);
    await page.click("Send");
    await page.pass(1_000);
    expect(page.home.typed(1)[0]).toBe("a\rb");
  });

  it("don't go with the Enter that picks an input method's word", async () => {
    await open();
    const box = screen.getByPlaceholderText<HTMLTextAreaElement>("Ask for changes");
    await page.fill(box, "日本");
    pickWord(box);
    await page.pass(1_000);
    expect(page.home.typed(1)).toEqual([]);
    expect(box.value).toBe("日本");
  });

  it("keep the keyboard in the box on an input method's Escape", async () => {
    await open();
    const box = screen.getByPlaceholderText<HTMLTextAreaElement>("Ask for changes");
    await page.fill(box, "日本");
    pickWord(box, "Escape");
    expect(document.activeElement).toBe(box);
  });

  it("keep your reply when it couldn't be sent", async () => {
    await open();
    const box = screen.getByPlaceholderText<HTMLTextAreaElement>("Ask for changes");
    await page.fill(box, "Smaller");
    await page.drop(page.home);
    await page.click("Send");
    expect(box.value).toBe("Smaller");
    expect(page.hash()).toBe("");
  });

  it("on another machine are read and answered there", async () => {
    await open({ host: "box" });
    expect(page.asked.map((a) => a.path)).toContain("/hosts/box/api/review/1");
    await page.click("Commit it");
    await page.pass(1_000);
    expect(page.box.typed(1)[1]).toBe("\r");
    expect(page.home.typed(1)).toEqual([]);
    expect(page.hash()).toBe("#/s/1@box");
  });

  it("move with the keys", async () => {
    await open();
    await page.press("jjjk");
    expect(scrolled).toEqual(["a.ts", "b.md", "b.md", "a.ts"]);
    await page.press("o");
    expect(isOpen("a.ts")).toBe("false");
    const asked = page.asked.length;
    await page.press("r");
    expect(page.asked).toHaveLength(asked + 1);
    await page.press("i{Escape}q");
    expect(page.hash()).toBe("#/s/1");
    location.hash = "";
    await page.click("Back");
    expect(page.hash()).toBe("#/s/1");
  });
});

describe("the review run", () => {
  const url = (n: number) => `https://x/pull/${n}`;
  const move = (n: number, kind = "merge") => ({ kind, text: `merge PR #${n}`, what: "", door: { to: "pr", url: url(n) }, from: [], last_ms: 1 });
  const watched = (n: number, more: object = {}) => ({ url: url(n), project: "/r", state: "green", detail: "green", read_at: 1, order: n, ...more });
  const review = (n: number, more: object = {}) => ({ url: url(n), title: `change ${n}`, watched: watched(n), session: 1, files: [file(`f${n}.ts`), file(`g${n}.ts`)], omitted: 0, ...more });
  const name = () => document.querySelector(".review-run-name")?.textContent;

  async function open({ size = "wide" as Size, moves = [move(1), move(2)] as object[], reviews = {} as Record<number, object | Error>, ready = (_: Page) => {} } = {}) {
    page = await openPage({ size });
    watchScroll();
    page.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [watched(1), watched(2), watched(3)], on: true };
    page.home.answers.review_pr = (m) => {
      const n = Number(/\d+$/.exec(m.url as string)![0]);
      const set = reviews[n];
      return set instanceof Error ? set : { t: "pr_review", review: review(n, set) };
    };
    page.home.answers.merge_pr = (m) => ({ t: "text", text: `merged ${m.url}` });
    page.home.answers.comment_pr = { t: "text", text: "sent to s1" };
    ready(page);
    await page.push(page.home, { t: "queue", items: [], moves });
    const { ReviewRun } = await import("./ReviewRun");
    await page.show(<ReviewRun />);
  }

  it("takes the merge-ready PRs in merge order, each once, and nothing else", async () => {
    await open({ moves: [move(3), move(9, "review"), move(1), move(3)] });
    expect(page.text()).toContain("Review run 1 of 2");
    expect(name()).toBe("PR #1 change 1");
    await page.click("Skip");
    expect(name()).toBe("PR #3 change 3");
  });

  it("goes on in the order Home had when the order can't be read", async () => {
    await open({ moves: [move(2), move(1)], ready: (p) => (p.home.answers.supervisor_watch = new Error("off")) });
    expect(name()).toBe("PR #2 change 2");
  });

  it("says how each stands before you merge it", async () => {
    await open({
      reviews: {
        1: { watched: watched(1, { detail: "9 checks passed", merge_note: "Collides with PR #2 in store.ts" }), session: null, handoff: { done: "Fixed login", left: ["#12", "docs"], you: [] }, omitted: 2, diff_error: "The diff is too big" },
      },
    });
    for (const t of ["green · 9 checks passed · first to merge", "Collides with PR #2 in store.ts", "Done Fixed login", "Left #12, docs", "Its session has ended: a comment resumes it.", "The diff is too big", "2 files +2 −2 · 2 too big to show"]) expect(page.text()).toContain(t);
    await page.click("Skip");
    expect(page.text()).toContain("green · second to merge");
    expect(page.text()).toContain("Collides with no other open PR");
    expect(page.text()).not.toContain("Its session has ended");
  });

  it("merges the one shown, then reads the next again", async () => {
    await open();
    await page.click("Merge");
    expect(page.home.got("merge_pr")).toEqual([{ t: "merge_pr", url: url(1) }]);
    expect(page.toast()).toBe(`Merged ${url(1)}`);
    expect(page.text()).toContain("1 of 1");
    expect(name()).toBe("PR #2 change 2");
    expect(page.home.got("review_pr").map((m) => m.url)).toEqual([url(1), url(2)]);
    await page.click("Skip");
    expect(page.toast()).toBe("Review run over: merged 1, skipped 1");
    expect(page.hash()).toBe("#/");
  });

  it("merges once however often it's pressed, and nothing else until it's done", async () => {
    await open();
    page.home.holding = true;
    await page.press("mm");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Merging PR #1…" }).disabled).toBe(true);
    await page.press("{ArrowRight}c");
    expect(name()).toBe("PR #1 change 1");
    expect(screen.queryByRole("textbox")).toBeNull();
    page.home.release();
    await page.pass();
    expect(page.home.got("merge_pr")).toHaveLength(1);
  });

  it("says why it couldn't merge, and stays on it", async () => {
    await open({ ready: (p) => (p.home.answers.merge_pr = new Error("not mergeable")) });
    await page.click("Merge");
    expect(page.toast()).toBe("not mergeable");
    expect(name()).toBe("PR #1 change 1");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Merge" }).disabled).toBe(false);
  });

  it("doesn't merge one it couldn't read", async () => {
    await open({ reviews: { 1: new Error("gh isn't logged in") } });
    expect(page.text()).toContain("Couldn't read it: gh isn't logged in");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Merge" }).disabled).toBe(true);
    await page.press("m");
    expect(page.home.got("merge_pr")).toEqual([]);
  });

  it("isn't reshuffled by what Home hears meanwhile", async () => {
    await open({ moves: [move(2), move(3)] });
    await page.push(page.home, { t: "queue", items: [], moves: [move(1), move(3)] });
    expect(name()).toBe("PR #2 change 2");
    expect(page.text()).toContain("1 of 2");
  });

  it("sends a comment to its session", async () => {
    await open();
    await page.press("c");
    await page.pass(10);
    const box = () => screen.queryByRole<HTMLTextAreaElement>("textbox");
    expect(document.activeElement).toBe(box());
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Send" }).disabled).toBe(true);
    await page.press(" {Enter}");
    expect(page.home.got("comment_pr")).toEqual([]);
    await page.press("Why?");
    // Picking an input method's word isn't sending it.
    pickWord(box()!);
    await page.pass();
    expect(page.home.got("comment_pr")).toEqual([]);
    await page.press("{Enter}");
    expect(page.home.got("comment_pr")).toEqual([{ t: "comment_pr", url: url(1), text: "Why?" }]);
    expect(page.toast()).toBe("Comment sent to s1");
    expect(box()).toBeNull();
    // Typed m and Enter were the comment's, not the run's.
    expect(page.home.got("merge_pr")).toEqual([]);
  });

  it("keeps a comment, and the keyboard in it, on an input method's Escape", async () => {
    await open();
    await page.click("Comment");
    const box = screen.getByRole<HTMLTextAreaElement>("textbox");
    await page.fill(box, "日本");
    pickWord(box, "Escape");
    await page.pass();
    expect(screen.queryByRole("textbox")).toBe(box);
    expect(box.value).toBe("日本");
    expect(document.activeElement).toBe(box);
  });

  it("keeps a comment it couldn't send, and drops one with Escape", async () => {
    await open({ ready: (p) => (p.home.answers.comment_pr = new Error("its session is gone")) });
    await page.click("Comment");
    const box = screen.getByRole<HTMLTextAreaElement>("textbox");
    await page.fill(box, "Why?");
    await page.click("Send");
    expect(page.toast()).toBe("Can't send it: its session is gone");
    expect(box.value).toBe("Why?");
    await page.user.click(box);
    await page.press("{Escape}");
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("is over at once with nothing to merge", async () => {
    await open({ moves: [] });
    expect(page.toast()).toBe("Review run over");
    expect(page.hash()).toBe("#/");
  });

  it("has its keys: files, the PR's page, and out", async () => {
    const opened: string[] = [];
    await open();
    window.open = ((u: string) => void opened.push(u)) as never;
    expect([isOpen("f1.ts"), isOpen("g1.ts")]).toEqual(["true", "true"]);
    await page.press("jj{Enter}");
    expect(scrolled).toEqual(["g1.ts", "g1.ts"]);
    expect([isOpen("f1.ts"), isOpen("g1.ts")]).toEqual(["true", "false"]);
    await page.press("k{Enter}");
    expect(isOpen("f1.ts")).toBe("false");
    await page.user.click(head("g1.ts"));
    expect(isOpen("g1.ts")).toBe("true");
    await page.press("o");
    expect(opened).toEqual([url(1)]);
    await page.press("{ArrowRight}");
    expect(name()).toBe("PR #2 change 2");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/");
  });
});
