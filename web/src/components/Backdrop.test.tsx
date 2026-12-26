// @vitest-environment happy-dom
// What's drawn behind the page: the rain of a look that has it, and a theme
// pack's own module.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, openPage, screen, type Page } from "../screen.testkit";

let page: Page;
/** What was drawn: a glyph at a place, or a stroke, by its color. */
let drawn: { what: string; at?: [number, number]; color: string }[] = [];
let frames: Map<number, (t: number) => void>;
let hidden = false;
beforeEach(() => {
  drawn = [];
  frames = new Map();
  hidden = false;
  const ctx = {
    fillStyle: "", strokeStyle: "", setTransform() {}, fillRect() {}, beginPath() {}, moveTo() {}, lineTo() {},
    fillText(what: string, x: number, y: number) { drawn.push({ what, at: [x, y], color: this.fillStyle }); },
    stroke() { drawn.push({ what: "rune", color: this.strokeStyle }); },
  };
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => ctx) as never);
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
});
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
  document.documentElement.removeAttribute("style");
});
/** Holds the page's frames, to draw them by hand. */
const holdFrames = () => {
  let n = 0;
  vi.stubGlobal("requestAnimationFrame", (f: (t: number) => void) => (frames.set(++n, f), n));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
};
/** Draws what waits for a frame, at `t`. */
const frame = (t: number) => {
  const now = [...frames.values()];
  frames.clear();
  now.forEach((f) => f(t));
};
const canvas = () => document.querySelector("canvas");

describe("the rain", () => {
  const rain = async (vars: Record<string, string> = {}, glyphs?: string) => {
    page = await openPage();
    holdFrames();
    for (const [k, v] of Object.entries(vars)) document.documentElement.style.setProperty(k, v);
    const { Rain } = await import("./Rain");
    await page.show(<Rain glyphs={glyphs} />);
  };

  it("falls a frame at a time, each drop's head ahead of its trail", async () => {
    await rain({ "--rain-head": "#0f0", "--rain-trail": "#030" }, "X");
    // One column every 16 pixels.
    expect(canvas()!.width).toBe(1400);
    frame(100);
    const heads = drawn.filter((d) => d.color === "#0f0");
    expect(heads.length).toBeGreaterThan(0);
    expect(new Set(drawn.map((d) => d.what))).toEqual(new Set(["X"]));
    for (const h of heads) expect(drawn).toContainEqual({ what: "X", at: [h.at![0], h.at![1] - 16], color: "#030" });
    // Too soon for another.
    const n = drawn.length;
    frame(110);
    expect(drawn).toHaveLength(n);
    for (let t = 200; t < 20_000; t += 100) frame(t);
    expect(Math.max(...drawn.map((d) => d.at![1]))).toBeGreaterThan(500);
  });

  it("has hex or runes where the look asks", async () => {
    await rain({ "--rain-glyphs": "hex" });
    frame(100);
    expect(drawn.every((d) => /^[0-9A-F]$/.test(d.what))).toBe(true);
    closePage();
    drawn = [];
    await rain({ "--rain-glyphs": "runes" });
    frame(100);
    expect(new Set(drawn.map((d) => d.what))).toEqual(new Set(["rune"]));
  });

  it("stops in a hidden tab, and once it's gone", async () => {
    await rain();
    hidden = true;
    frame(100);
    expect([frames.size, drawn.length]).toEqual([0, 0]);
    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(frames.size).toBe(1);
    vi.stubGlobal("innerWidth", 160);
    window.dispatchEvent(new Event("resize"));
    expect(canvas()!.width).toBe(160);
    frame(300);
    expect(Math.max(...drawn.map((d) => d.at![0]))).toBeLessThan(160);
    await page.turn(<p>gone</p>);
    expect(frames.size).toBe(0);
  });
});

describe("a theme pack", () => {
  type Said = { needs: number; working: number; workingSince: number | null };
  const said: (Said | "mounted" | "destroyed")[] = [];
  /** A module that says what it's told, as the pack's `index.js`. */
  const MODULE = `data:text/javascript,export const mount = (...a) => globalThis.packMount(...a);//`;
  const open = async ({ base = MODULE, glyphs = null as string | null, mount = async () => ({ update: (s: Said) => void said.push({ ...s }), destroy: () => void said.push("destroyed") }) } = {}) => {
    said.length = 0;
    page = await openPage();
    vi.stubGlobal("packMount", async (...a: unknown[]) => (said.push("mounted"), (mount as (...a: unknown[]) => unknown)(...a)));
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
    page.home.answers.list = { t: "sessions", sessions: [] };
    await page.pass(5_000);
    const { setPacks } = await import("../lib/theme");
    setPacks([{ name: "owl", about: "", vars: {}, base, glyphs } as never]);
    const { Backdrop } = await import("./Backdrop");
    await page.show(<div className="page"><Backdrop look="owl" /></div>);
    vi.useRealTimers();
    await new Promise((r) => setTimeout(r, 30));
    vi.useFakeTimers();
    await page.pass();
  };

  it("draws itself, told how many wait and work", async () => {
    await open();
    expect(said).toEqual(["mounted", { needs: 0, working: 0, workingSince: null }]);
    page.store.useApp.setState({ sessions: [agent(1), agent(2, { status: { since_ms: 5 } }), agent(3, { exited: { code: 0 } })] as never });
    await page.pass();
    expect(said.at(-1)).toEqual({ needs: 0, working: 2, workingSince: 5 });
    await page.turn(<p>gone</p>);
    expect(said.at(-1)).toBe("destroyed");
  });

  it("covers the page, or only the list's column beside an open session", async () => {
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ left: 60, right: 460 } as DOMRect);
    await open();
    const layer = () => document.querySelector<HTMLElement>(".pack-layer")!;
    expect(layer().style.width).toBe("1340px");
    document.body.insertAdjacentHTML("beforeend", '<div class="split-pane"></div>');
    window.dispatchEvent(new Event("resize"));
    expect([layer().style.left, layer().style.width]).toEqual(["60px", "400px"]);
    // Home's own pane shows it through.
    document.querySelector(".split-pane")!.innerHTML = '<div class="home-pane"></div>';
    window.dispatchEvent(new Event("hashchange"));
    await page.pass(50);
    expect(layer().style.width).toBe("1340px");
    document.querySelector(".split-pane")!.remove();
  });

  it("falls back to rain with its glyphs when its module fails", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await open({ glyphs: "Q", mount: async () => { throw new Error("broken"); } });
    expect(warn).toHaveBeenCalled();
    expect(document.querySelector(".pack-layer")).toBeNull();
    expect(canvas()).toBeTruthy();
    holdFrames();
    document.documentElement.style.setProperty("--rain-glyphs", "runes");
    const { Backdrop } = await import("./Backdrop");
    await page.turn(<p />);
    await page.turn(<Backdrop look="owl" />);
    vi.useRealTimers();
    await new Promise((r) => setTimeout(r, 30));
    vi.useFakeTimers();
    await page.pass();
    drawn = [];
    frame(100);
    expect(new Set(drawn.map((d) => d.what))).toEqual(new Set(["Q"]));
  });

  it("is taken down when it finishes loading after you've left", async () => {
    let ready = () => {};
    await open({ mount: () => new Promise((r) => (ready = () => r({ update: (s: Said) => void said.push(s), destroy: () => void said.push("destroyed") }))) as never });
    await page.turn(<p>gone</p>);
    expect(said).toEqual(["mounted"]);
    ready();
    await page.pass();
    expect(said).toEqual(["mounted", "destroyed"]);
  });
});

it("draws nothing for a plain look, and rain for one that has it", async () => {
  page = await openPage();
  const { Backdrop } = await import("./Backdrop");
  await page.show(<Backdrop look="nord" />);
  expect(canvas()).toBeNull();
  await page.turn(<Backdrop look="matrix" />);
  expect(canvas()).toBeTruthy();
  expect(screen.queryByRole("img")).toBeNull();
});
