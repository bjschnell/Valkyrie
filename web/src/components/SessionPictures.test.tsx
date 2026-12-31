// @vitest-environment happy-dom
// What a session's agent showed (#744) and its item's mockups, beside it: the tiles,
// one picture or live page, and the ways between them.
import { act } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Picture } from "../proto";
import { agent, closePage, NOON, openPage, screen, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const PNG = "data:image/png;base64,iVBORw0KGgo=";
const pic = (id: number, more: object = {}) => ({ id, kind: "picture", label: `shot ${id}`, at: S - 600 + id, ...more }) as Picture;
const page4 = pic(4, { kind: "page", label: "The flow" });
const link5 = pic(5, { kind: "link", label: "Published", url: "https://claude.ai/artifact/x" });

let page: Page;
const file = vi.fn();
const step = vi.fn();
let onScreen: (() => void)[] = [];

async function open(pictures: Picture[] | Error, { items = [], steps = [], host = "", size = "wide" as Size }: { items?: object[]; steps?: object[]; host?: string; size?: Size } = {}) {
  vi.doMock("../lib/api", async (real) => ({ ...(await real<object>()), shownFile: file, stepImage: step }));
  onScreen = [];
  vi.stubGlobal("IntersectionObserver", class {
    constructor(private seen: (e: object[]) => void) {}
    observe() {
      onScreen.push(() => this.seen([{ isIntersecting: true }]));
    }
    disconnect() {}
  });
  file.mockImplementation(async (_t, _s, id: number) => (id === 4 ? { html: "<b>flow</b>" } : { src: PNG }));
  step.mockResolvedValue(PNG);
  page = await openPage({ size, box: host !== "", ready: (p) => {
    const d = host ? p.box : p.home;
    d.answers.list = { t: "sessions", sessions: [agent(1, { chat: "/t.jsonl" })] };
    d.answers.docs = { t: "docs", docs: [] };
    d.answers.session_files = { t: "session_files", files: [], passing: [] };
    d.answers.pictures = (pictures instanceof Error ? pictures : { t: "pictures", pictures }) as never;
    d.answers.item_steps = { t: "item_steps", steps, answers: [], moved: [] } as never;
  } });
  await page.pass(5_000);
  if (items.length) await page.push(page.home, { t: "items", items });
  const { SessionView } = await import("./SessionView");
  await page.store.open(1, host);
  await page.show(<SessionView id={1} host={host} />);
  await page.pass();
}
const pane = () => document.querySelector(".session-docs");
const title = () => document.querySelector(".session-docs-title")?.textContent;
const names = () => [...document.querySelectorAll(".session-pic .row-name")].map((e) => e.textContent);
const picked = () => document.querySelector(".session-pic.current .row-name")?.textContent;

afterEach(() => {
  closePage();
  vi.doUnmock("../lib/api");
  file.mockReset();
  step.mockReset();
});

describe("the tiles", () => {
  it("are listed first, and fetch a picture only once it's on screen", async () => {
    await open([link5, page4, pic(3)]);
    expect(screen.getByRole("button", { name: /^Docs and files/ }).textContent).toBe("3");
    await page.press("D");
    expect(names()).toEqual(["Published", "The flow", "shot 3"]);
    expect(file).not.toHaveBeenCalled();
    await act(async () => onScreen.forEach((f) => f()));
    await page.pass();
    expect(file.mock.calls.map((c) => c[2])).toEqual([3]);
    expect(document.querySelectorAll(".session-pic img")).toHaveLength(1);
    const out = screen.getByRole("link", { name: /Published/ });
    expect([out.getAttribute("href"), out.getAttribute("rel")]).toEqual(["https://claude.ai/artifact/x", "noopener noreferrer"]);
  });

  it("leave out a link that isn't a web address, and an older daemon's none", async () => {
    await open([pic(6, { kind: "link", url: "javascript:x()" }), pic(7, { kind: "tape" })]);
    expect(screen.queryByRole("button", { name: /^Docs and files/ })).toBeNull();
    closePage();
    await open(new Error("run valk upgrade"));
    await page.press("D");
    expect(page.text()).toContain("hasn't written a doc");
    expect(page.text()).not.toContain("Couldn't list");
  });

  it("have its item's mockups, which are approved on the card", async () => {
    const steps = { count: 1, stands: [], mockup: { step: 1, at: S, by: "claude", state: "waiting" } };
    const on = item(9, { boot: 1, updated: S, number: 12, status: "open", sessions: [1], steps });
    const proof = [{ is: "image", name: "1-1.png", label: "phone" }];
    await open([pic(3)], { items: [on], steps: [{ id: 1, kind: "mockup", by: "claude", at: S, outcome: "done", proof }] });
    await page.press("D");
    expect(names()).toEqual(["phone", "shot 3"]);
    expect(page.text()).toContain("#12 · waiting on you");
    await page.click(/phone/);
    expect(step.mock.calls[0].slice(1, 3)).toEqual([9, "1-1.png"]);
    expect(screen.getByRole("link", { name: "Open #12 to approve" }).getAttribute("href")).toBe("#/backlog/9");
    expect(screen.queryByRole("button", { name: /Approve/ })).toBeNull();
  });
});

describe("one", () => {
  it("opens straight away when it's all there is, from its own machine", async () => {
    await open([pic(3)], { host: "box" });
    await page.press("D");
    expect(title()).toBe("shot 3");
    expect(file.mock.calls[0].slice(1)).toEqual([1, 3, "box"]);
    await page.press("{Escape}");
    expect(pane()).toBeNull();
  });

  it("goes to the next and back by button and by key, past a link", async () => {
    await open([page4, link5, pic(3), pic(2)]);
    await page.press("D");
    await page.press("jj");
    expect(picked()).toBe("shot 3");
    await page.press("{Enter}");
    expect(page.text()).toContain("2 of 3");
    await page.click("Next");
    expect(title()).toBe("shot 2");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Next" }).disabled).toBe(true);
    await page.press("{ArrowRight}{ArrowLeft}{ArrowLeft}");
    expect(title()).toBe("The flow");
  });

  it("takes the whole window, and Esc gives it back before it goes back", async () => {
    await open([pic(3), pic(2)]);
    await page.press("D");
    await page.click(/shot 3/);
    await page.click("Full screen");
    expect(pane()!.className).toContain("full");
    await page.press("{Escape}");
    expect(pane()!.className).not.toContain("full");
    expect(title()).toBe("shot 3");
    await page.press("{Escape}");
    expect(title()).toBe("From this session");
  });

  it("that can't be fetched says why", async () => {
    await open([pic(3), pic(2)]);
    file.mockRejectedValue(new Error("the picture is gone"));
    await page.press("D");
    await page.click(/shot 3/);
    expect(page.text()).toContain("Couldn't open it: the picture is gone");
  });
});

describe("a live page", () => {
  it("runs in the empty frame, which alone is given its text", async () => {
    await open([page4, pic(3)]);
    await page.press("D");
    await page.click(/The flow/);
    const frame = document.querySelector("iframe")!;
    expect(frame.getAttribute("src")).toBe("/picture-frame");
    expect(frame.getAttribute("srcdoc")).toBeNull();
    // Never its own origin back, nor a way out of the frame.
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts allow-forms allow-modals");
    const given = vi.fn();
    const inside = { postMessage: given };
    Object.defineProperty(frame, "contentWindow", { value: inside });
    const says = (source: unknown, data: unknown) => {
      const e = new MessageEvent("message", { data });
      Object.defineProperty(e, "source", { value: source });
      act(() => void window.dispatchEvent(e));
    };
    says(window, "picture-frame");
    says(inside, "anything else");
    expect(given).not.toHaveBeenCalled();
    says(inside, "picture-frame");
    expect(given.mock.calls).toEqual([["<b>flow</b>", "*"]]);
  });
});
