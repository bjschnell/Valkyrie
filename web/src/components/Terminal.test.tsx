// @vitest-environment happy-dom
// The terminal in a session's page: who has the keyboard and the mouse, what a
// program is sent for each key, paste, click and wheel turn, and its history.
import { useRef, useState } from "react";
import { act, createEvent } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, openPage, screen, type Page, type Size } from "../screen.testkit";

// happy-dom lays nothing out: a pane of 100 by 20 cells, each 8 by 17 pixels.
const CELL = { w: 8, h: 17 };
let pane = { width: 800, height: 340 };
let resized: (() => void)[] = [];
beforeEach(() => {
  pane = { width: 800, height: 340 };
  resized = [];
  vi.stubGlobal("ResizeObserver", class {
    constructor(private f: () => void) {}
    observe = () => void resized.push(this.f);
    disconnect = () => void (resized = resized.filter((f) => f !== this.f));
  });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { left: 0, top: 0, width: this.className === "probe" ? CELL.w * 50 : 0, height: 0 } as DOMRect;
  });
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(() => pane.width);
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(() => pane.height);
  Element.prototype.setPointerCapture = () => {};
  document.head.innerHTML = `<style>.screen pre { line-height: ${CELL.h}px; padding: 0 }</style>`;
});
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
  document.head.innerHTML = "";
});

interface Setup {
  size?: Size;
  lines?: string[];
  modes?: object;
  view?: "grid" | "reflow";
  live?: boolean;
  /** Has the keyboard from the start. */
  typing?: boolean;
  command?: string;
  host?: string;
  links?: boolean;
  screen?: { [k: string]: unknown } | null;
}
let page: Page;
const opened: string[] = [];
const push = async (lines: string[], modes: object = {}, { session = 1, ...more }: { session?: number; [k: string]: unknown } = {}, d = page.home) => {
  await page.push(d, {
    t: "screen",
    session,
    update: {
      full: true, size: { cols: 80, rows: lines.length }, rows: lines.map((text, y) => ({ y, spans: text ? [{ x: 0, text }] : [] })),
      cursor: { x: 2, y: 0, visible: true, shape: "block" }, modes, title: null, ...more,
    },
  });
  await page.pass(100);
};
async function open({ size = "wide", lines = ["$ make", "ok"], modes = {}, view = "grid", live = true, typing = false, command = "claude", host = "", links = false, screen: more = {} }: Setup = {}) {
  page = await openPage({ size, box: host !== "" });
  opened.length = 0;
  for (const d of [page.home, page.box]) d.answers.list = { t: "sessions", sessions: [1, 2].map((n) => agent(n, { command: [command], status: { agent: command } })) };
  await page.pass(5_000);
  const { ScreenView } = await import("./Terminal");
  const { DocOpener, FileOpener } = await import("./docRefs");
  const asked = (paths: string[]) => void opened.push(`ask ${paths.join(" ")}`);
  function Pane() {
    const ref = useRef<HTMLDivElement>(null);
    const [has, setHas] = useState(typing);
    const [files] = useState({ passing: new Map([["src/a.md", { file: "src/a.md" }]]), ask: asked, open: (p: string) => void opened.push(`file ${p}`) });
    const it = (
      <>
        <ScreenView view={view} scroller={ref} typing={has} onTyping={setHas} live={live} />
        <button>Elsewhere</button>
        <div className="palette">Palette</div>
      </>
    );
    return links ? (
      <DocOpener.Provider value={(k) => void opened.push(`doc ${k}`)}>
        <FileOpener.Provider value={files}>{it}</FileOpener.Provider>
      </DocOpener.Provider>
    ) : it;
  }
  await page.store.open(1, host);
  await page.show(<Pane />);
  if (more) await push(lines, modes, more, host ? page.box : page.home);
}
const pre = () => document.querySelector<HTMLElement>(".screen")!;
const typing = () => pre().classList.contains("typing");
const field = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Terminal input" });
const typed = (session = 1, d = page.home) => d.typed(session).join("");
const key = async (k: string, init: object = {}) => {
  const press: Event & { getModifierState?: () => boolean } = createEvent.keyDown(document.activeElement ?? document.body, { key: k, code: /^[a-z]$/i.test(k) ? `Key${k.toUpperCase()}` : k, ...init });
  // happy-dom says AltGr is down whenever Alt is.
  press.getModifierState = () => false;
  const took = !fireEvent(document.activeElement ?? document.body, press);
  await page.pass();
  return took;
};
/** An event with every field given: happy-dom's own drop some. */
const event = (type: string, fields: object) => Object.assign(new Event(type, { bubbles: true, cancelable: true }), fields);
/** The mouse at a cell. */
const at = (x: number, y: number, more: object = {}) => ({ pointerType: "mouse", pointerId: 1, clientX: x * CELL.w + 1, clientY: y * CELL.h + 1, ...more });
const click = async (el: Element = pre(), init: object = at(0, 0)) => {
  fireEvent.pointerDown(el, init);
  fireEvent.pointerUp(el, init);
  await page.pass();
};
const wheel = async (deltaY: number, more: object = {}) => {
  fireEvent(pre(), event("wheel", { deltaY, deltaMode: 1, ctrlKey: false, ...at(3, 1), ...more }));
  await page.pass();
};
const note = () => document.querySelector(".screen-note")?.textContent;

describe("the screen", () => {
  it("shows the grid with its cursor, or the lines reflowed", async () => {
    await open({ lines: ["$ make", ""], screen: { cursor: { x: 3, y: 1, visible: true, shape: "bar" } } });
    expect([...document.querySelectorAll(".line")].map((l) => l.textContent)).toEqual(["$ make", " "]);
    const cursor = document.querySelector<HTMLElement>(".cursor")!;
    expect(cursor.className).toContain("cursor-bar");
    expect(cursor.style.left).toContain("3ch");
    closePage();
    await open({ screen: { cursor: { x: 0, y: 0, visible: false } } });
    expect(document.querySelector(".cursor")).toBeNull();
    closePage();
    await open({ view: "reflow" });
    expect(pre().textContent).toContain("$ make");
    expect(document.querySelector(".cursor")).toBeNull();
  });

  it("says it's opening until the first one comes", async () => {
    await open({ screen: null });
    expect(pre().textContent).toBe("Opening…");
  });

  it("follows new output, unless you scrolled up to read", async () => {
    await open();
    let top = 0;
    Object.defineProperties(pre(), { scrollHeight: { value: 1000 }, clientHeight: { value: 300 }, scrollTop: { get: () => top, set: (v) => (top = v) } });
    await push(["a"]);
    expect(top).toBe(1000);
    top = 100;
    fireEvent.scroll(pre());
    await push(["b"]);
    expect(top).toBe(100);
    top = 690;
    fireEvent.scroll(pre());
    await push(["c"]);
    expect(top).toBe(1000);
  });
});

describe("the keyboard", () => {
  it("is the program's once you click it, and yours again when you click elsewhere", async () => {
    await open();
    expect(note()).toBe("Click to type");
    await key("a");
    expect(typed()).toBe("");
    await click();
    expect(typing()).toBe(true);
    expect(document.activeElement).toBe(field());
    await key("a");
    // The palette over it is a detour.
    await click(document.querySelector(".palette")!);
    expect(typing()).toBe(true);
    await click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(typing()).toBe(false);
    await key("b");
    expect(typed()).toBe("a");
  });

  it.each([
    ["on a phone", { size: "phone" as Size }],
    ["once it has ended", { live: false }],
  ])("isn't taken %s", async (_, setup) => {
    await open(setup);
    await click();
    expect(typing()).toBe(false);
    expect(note()).toBeUndefined();
  });

  it("sends every key as the program asked for it", async () => {
    await open({ typing: true, modes: { app_cursor: true } });
    for (const [k, init] of [["a"], ["Enter"], ["Backspace"], ["ArrowUp"], ["c", { ctrlKey: true }], ["k", { ctrlKey: true }], ["Enter", { shiftKey: true }]] as [string, object?][]) {
      expect(await key(k, init)).toBe(true);
    }
    expect(page.home.typed(1)).toEqual(["a", "\r", "\x7f", "\x1bOA", "\x03", "\x0b", "\x1b\r"]);
  });

  it("gives a shell a plain Enter for Shift+Enter", async () => {
    await open({ typing: true, command: "bash" });
    await key("Enter", { shiftKey: true });
    expect(typed()).toBe("\r");
  });

  it("leaves the app its own keys, and the palette what's typed in it", async () => {
    await open({ typing: true });
    expect(await key("j", { altKey: true })).toBe(false);
    expect(await key("K", { ctrlKey: true, shiftKey: true })).toBe(false);
    fireEvent.keyDown(document.querySelector(".palette")!, { key: "x", code: "KeyX" });
    fireEvent.paste(document.querySelector(".palette")!, { clipboardData: { files: [], getData: () => "x" } });
    await page.pass();
    expect(typed()).toBe("");
  });

  it("comes back with Ctrl+Shift+Enter", async () => {
    await open({ typing: true });
    expect(await key("Enter", { ctrlKey: true, shiftKey: true })).toBe(true);
    expect(typing()).toBe(false);
    expect(typed()).toBe("");
  });

  it("types an input method's word once, when it's done", async () => {
    await open({ typing: true });
    expect(await key("k", { isComposing: true })).toBe(false);
    expect(await key("Process", { keyCode: 229 })).toBe(false);
    field().value = "日本";
    fireEvent(field(), new InputEvent("input", { bubbles: true, isComposing: true }));
    expect(page.home.got("input")).toEqual([]);
    fireEvent(field(), event("compositionend", { data: "日本" }));
    fireEvent.input(field());
    await page.pass(10);
    const text = () => new TextDecoder().decode(new Uint8Array(page.home.got("input").flatMap((m) => m.data as number[])));
    expect(text()).toBe("日本");
    expect(field().value).toBe("");
    // A dead key's letter lands in the field on its own.
    expect(await key("Dead", { code: "Quote" })).toBe(false);
    fireEvent.input(field(), { target: { value: "é" } });
    expect(text()).toBe("日本é");
    expect(field().value).toBe("");
  });

  it("types nothing into a session whose screen hasn't come", async () => {
    await open({ typing: true });
    await act(() => page.store.open(2));
    expect(await key("x")).toBe(true);
    fireEvent.paste(window, { clipboardData: { files: [], getData: () => "rm -rf /" } });
    expect([typed(1), typed(2)]).toEqual(["", ""]);
    await push(["$ "], {}, { session: 2 });
    await key("y");
    expect([typed(1), typed(2)]).toEqual(["", "y"]);
  });

  it("goes to the session's own machine", async () => {
    await open({ typing: true, host: "box" });
    await key("a");
    expect(typed(1, page.box)).toBe("a");
    expect(typed()).toBe("");
  });

  it("tells a program that asked when it has it, each session its own", async () => {
    const focus = { focus_events: true };
    await open({ modes: focus });
    await click();
    expect(typed()).toBe("\x1b[I");
    fireEvent(window, new Event("blur"));
    fireEvent(window, new Event("focus"));
    expect(typed()).toBe("\x1b[I\x1b[O\x1b[I");
    await act(() => page.store.open(2));
    expect(typed()).toBe("\x1b[I\x1b[O\x1b[I\x1b[O");
    expect(typed(2)).toBe("");
    await push(["$ "], focus, { session: 2 });
    await click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(typed(2)).toBe("\x1b[I\x1b[O");
    expect(typed()).toBe("\x1b[I\x1b[O\x1b[I\x1b[O");
  });
});

describe("pasting and copying", () => {
  const paste = async (text: string, files: File[] = []) => {
    fireEvent.paste(window, { clipboardData: { files, getData: () => text } });
    await page.pass(10);
  };

  it("pastes text whole where the program takes it, line by line where not", async () => {
    await open({ typing: true, modes: { bracketed_paste: true } });
    await paste("one\r\ntwo");
    await paste("");
    expect(page.home.typed(1)).toEqual(["\x1b[200~one\rtwo\x1b[201~"]);
    await push(["$ "], {});
    await paste("ls\n");
    expect(page.home.typed(1)[1]).toBe("ls\r");
    // Ctrl+V with Shift is the browser's: the paste it makes comes as above.
    expect(await key("V", { ctrlKey: true, shiftKey: true })).toBe(false);
  });

  it("sends a pasted file up and types its path, or says why not", async () => {
    await open({ typing: true });
    page.http["/api/upload?name=a.txt"] = { body: { path: "/up/my a.txt" } };
    page.http["/api/upload?name=b.txt"] = { status: 413, body: "too big" };
    await paste("", [new File(["x"], "a.txt"), new File(["x"], "b.txt")]);
    expect(page.home.typed(1)).toEqual(['"/up/my a.txt" ']);
    expect(page.toast()).toBe("b.txt: too big");
  });

  it("types a pasted file's path where you pasted it, whatever is open when it's up", async () => {
    await open({ typing: true, modes: { bracketed_paste: true }, host: "box" });
    page.http["/hosts/box/api/upload?name=a.txt"] = page.http["/api/upload?name=a.txt"] = { body: { path: "/up/a.txt" } };
    const pasteThenOpen = async (session: number, host: string) => {
      fireEvent.paste(window, { clipboardData: { files: [new File(["x"], "a.txt")], getData: () => "" } });
      await act(() => page.store.open(session, host));
      await page.pass(10);
    };
    // The same number on another machine is another session.
    await pasteThenOpen(1, "");
    expect(page.box.typed(1)).toEqual(["\x1b[200~/up/a.txt\x1b[201~ "]);
    await push(["$ "]);
    await pasteThenOpen(2, "");
    expect(page.home.typed(1)).toEqual(["/up/a.txt "]);
    expect(page.home.typed(2)).toEqual([]);
    // Its machine went away meanwhile: it says so rather than dropping it.
    await page.store.open(1, "box");
    await push(["$ "], {}, {}, page.box);
    fireEvent.paste(window, { clipboardData: { files: [new File(["x"], "a.txt")], getData: () => "" } });
    await act(() => {
      page.box.drop();
      return page.store.open(2, "");
    });
    await page.pass(10);
    expect(page.toast()).toBe("a.txt: not connected; its path wasn't typed");
    expect(page.home.typed(2)).toEqual([]);
  });

  /** Selects from one place in the grid to another. */
  const select = (from: [number, number], to: [number, number]) => {
    const text = (line: number) => document.querySelectorAll(".line")[line].firstChild!.firstChild!;
    const range = document.createRange();
    range.setStart(text(from[0]), from[1]);
    range.setEnd(text(to[0]), to[1]);
    getSelection()!.removeAllRanges();
    getSelection()!.addRange(range);
  };

  it("copies what's selected, a wrapped row joined to the next", async () => {
    const copied: string[] = [];
    vi.spyOn(navigator.clipboard, "writeText").mockImplementation(async (t) => void copied.push(t));
    await open({ typing: true, lines: ["one", "two", "three"] });
    await key("C", { ctrlKey: true, shiftKey: true });
    expect(copied).toEqual([]);
    select([0, 1], [1, 2]);
    await key("C", { ctrlKey: true, shiftKey: true });
    expect(copied).toEqual(["ne\ntw"]);
    // One that only touches a row's edge takes nothing of it, not even its line break.
    select([0, 0], [1, 3]);
    getSelection()!.getRangeAt(0).setStart(document.querySelector(".line")!, 1);
    await key("C", { ctrlKey: true, shiftKey: true });
    expect(copied[1]).toBe("two");
    expect(typed()).toBe("");
    await push(["one", "two"], {}, { rows: [{ y: 0, spans: [{ x: 0, text: "o".repeat(80) }], wrapped: true }, { y: 1, spans: [{ x: 0, text: "two" }] }], size: { cols: 80, rows: 2 } });
    select([0, 78], [1, 3]);
    const data = new Map<string, string>();
    const copy = event("copy", { clipboardData: { setData: (k: string, v: string) => void data.set(k, v) } });
    fireEvent(pre(), copy);
    expect(data.get("text/plain")).toBe("ootwo");
    expect(copy.defaultPrevented).toBe(true);
  });
});

describe("its size", () => {
  const sizes = () => page.home.got("resize").map((m) => m.size);

  it("is the pane's while you type in it, and only then", async () => {
    await open();
    expect(sizes()).toEqual([]);
    await click();
    expect(sizes()).toEqual([{ cols: 100, rows: 20 }]);
    pane = { width: 640, height: 340 };
    for (let i = 0; i < 3; i++) resized.forEach((f) => f());
    await page.pass(200);
    expect(sizes()).toEqual([{ cols: 100, rows: 20 }, { cols: 80, rows: 20 }]);
    resized.forEach((f) => f());
    await page.pass(200);
    expect(sizes()).toHaveLength(2);
    // Too small to be a terminal: mid-layout.
    pane = { width: 20, height: 10 };
    resized.forEach((f) => f());
    await page.pass(200);
    expect(sizes()).toHaveLength(2);
    await key("Enter", { ctrlKey: true, shiftKey: true });
    expect(resized).toEqual([]);
  });

  it("fits again when the app's font lands, its cells another width", async () => {
    const fonts = new EventTarget();
    Object.defineProperty(document, "fonts", { value: fonts, configurable: true });
    const width = CELL.w;
    try {
      await open();
      await click();
      CELL.w = 10;
      fonts.dispatchEvent(new Event("loadingdone"));
      await page.pass(200);
      expect(sizes()).toEqual([{ cols: 100, rows: 20 }, { cols: 80, rows: 20 }]);
      // Not the pane's once you leave it.
      await key("Enter", { ctrlKey: true, shiftKey: true });
      CELL.w = 8;
      fonts.dispatchEvent(new Event("loadingdone"));
      await page.pass(200);
      expect(sizes()).toHaveLength(2);
    } finally {
      CELL.w = width;
      Reflect.deleteProperty(document, "fonts");
    }
  });

  it("stays as it is while reflowed", async () => {
    await open({ typing: true, view: "reflow" });
    expect(sizes()).toEqual([]);
  });
});

describe("its history", () => {
  /** A daemon with 100 lines above a screen of `rows`. */
  const history = (rows = 2) => {
    page.home.answers.scrollback = (m) => {
      const a = m.anchor as { up?: number; from_top?: number };
      const from = Math.max(0, a.up !== undefined ? 100 - a.up : a.from_top!);
      return { t: "scrollback", from_top: from, history: 100, rows: Array.from({ length: rows }, (_, y) => ({ y, spans: [{ x: 0, text: `line ${from + y}` }] })) };
    };
  };
  const asks = () => page.home.got("scrollback").map((m) => m.anchor);

  it("comes with the wheel, and goes back to live at its end", async () => {
    await open();
    history();
    await wheel(3);
    expect(asks()).toEqual([]);
    await wheel(-5);
    expect(pre().textContent).toContain("line 95");
    expect(note()).toBe("↓ Live · 5 lines up");
    expect(document.querySelector(".cursor")).toBeNull();
    await wheel(-3);
    expect(note()).toBe("↓ Live · 8 lines up");
    await wheel(4);
    expect(note()).toBe("↓ Live · 4 lines up");
    await wheel(10);
    expect(pre().textContent).toContain("$ make");
    expect(asks()).toEqual([{ up: 5 }, { from_top: 92 }, { from_top: 96 }, { from_top: 106 }]);
    await wheel(-5);
    await page.click(/^↓ Live/);
    expect(pre().textContent).toContain("$ make");
  });

  it("goes by lines, whatever the wheel counts in", async () => {
    await open();
    history();
    await wheel(-10, { deltaMode: 0 });
    expect(asks()).toEqual([]);
    await wheel(-10, { deltaMode: 0 });
    expect(asks()).toEqual([{ up: 1 }]);
    await wheel(-30, { ctrlKey: true });
    expect(asks()).toHaveLength(1);
  });

  it("goes by pages with Shift+PageUp, and typing returns to live", async () => {
    await open({ typing: true, lines: ["a", "b", "c", "d", "e"] });
    history(5);
    await key("PageUp", { shiftKey: true });
    await key("PageUp", { shiftKey: true });
    await key("PageDown", { shiftKey: true });
    expect(note()).toBe("↓ Live · 4 lines up");
    expect(typed()).toBe("");
    await key("x");
    expect(note()).toBeUndefined();
    expect(typed()).toBe("x");
  });

  it("is read again when it reaches into the live screen", async () => {
    await open({ lines: ["a", "b", "c", "d", "e"] });
    history(5);
    await wheel(-2);
    expect(asks()).toHaveLength(1);
    await push(["a", "b", "c", "d", "f"]);
    await page.pass(300);
    expect(asks()).toEqual([{ up: 2 }, { from_top: 98 }]);
    await wheel(-20);
    await push(["a", "b", "c", "d", "g"]);
    await page.pass(300);
    expect(asks()).toHaveLength(3);
  });

  it("stays live when it can't be had, and isn't another session's", async () => {
    await open();
    page.home.answers.scrollback = new Error("gone");
    await wheel(-5);
    expect(note()).toBe("Click to type");
    history();
    await wheel(-5);
    await act(() => page.store.open(2));
    await push(["$ two"], {}, { session: 2 });
    expect(pre().textContent).toContain("$ two");
  });

  it("doesn't come back over the live screen when it answers late", async () => {
    await open();
    history();
    await wheel(-5);
    page.home.holding = true;
    await wheel(-5);
    await page.click(/^↓ Live/);
    page.home.release();
    await page.pass();
    expect(pre().textContent).toContain("$ make");
    expect(note()).toBeUndefined();
  });

  it("isn't a full-screen program's: it may take the wheel as arrows", async () => {
    await open({ typing: true, modes: { alt_screen: true, alt_scroll: true } });
    await wheel(-2);
    await wheel(1);
    expect(page.home.typed(1)).toEqual(["\x1b[A\x1b[A", "\x1b[B"]);
    await key("PageUp", { shiftKey: true });
    expect(asks()).toEqual([]);
    expect(page.home.typed(1)).toHaveLength(3);
  });

  it("waits until the pane itself has scrolled to its end", async () => {
    await open();
    history();
    Object.defineProperties(pre(), { scrollHeight: { value: 1000 }, clientHeight: { value: 300 }, scrollTop: { value: 200, writable: true } });
    await wheel(-5);
    expect(asks()).toEqual([]);
    pre().scrollTop = 0;
    await wheel(-5);
    expect(asks()).toHaveLength(1);
  });
});

describe("the mouse", () => {
  const MOUSE = { mouse_click: true, mouse_drag: true, mouse_sgr: true };
  const down = (x: number, y: number, more: object = {}) => fireEvent.pointerDown(pre(), at(x, y, { button: 0, buttons: 1, ...more }));
  const move = (x: number, y: number, more: object = {}) => fireEvent.pointerMove(pre(), at(x, y, { buttons: 1, ...more }));
  const up = (x: number, y: number, more: object = {}) => fireEvent.pointerUp(pre(), at(x, y, { button: 0, ...more }));

  it("clicks and drags in a program that asked, a report a cell", async () => {
    await open({ typing: true, modes: MOUSE, lines: ["one", "two", "three"] });
    down(2, 1);
    move(2, 1);
    move(4, 2);
    move(4, 2);
    up(4, 2);
    down(0, 0, { button: 2, ctrlKey: true });
    up(0, 0, { button: 2, ctrlKey: true });
    expect(page.home.typed(1)).toEqual(["\x1b[<0;3;2M", "\x1b[<32;5;3M", "\x1b[<0;5;3m", "\x1b[<18;1;1M", "\x1b[<18;1;1m"]);
    expect(pre().title).toContain("hold Shift to select text");
  });

  it("keeps its first click, Shift's, a finger's and the history's to itself", async () => {
    await open({ modes: MOUSE });
    await click();
    expect(typing()).toBe(true);
    down(1, 1, { shiftKey: true });
    up(1, 1, { shiftKey: true });
    down(1, 1, { pointerType: "touch" });
    up(1, 1, { pointerType: "touch" });
    expect(typed()).toBe("");
  });

  it("moves in one that asked to hear of it", async () => {
    await open({ typing: true, modes: { ...MOUSE, mouse_motion: true } });
    move(1, 0, { buttons: 0 });
    move(1, 0, { buttons: 0 });
    move(2, 0, { buttons: 0, shiftKey: true });
    expect(page.home.typed(1)).toEqual(["\x1b[<35;2;1M"]);
    await push(["a"], MOUSE);
    move(5, 0, { buttons: 0 });
    expect(page.home.typed(1)).toHaveLength(1);
  });

  it("turns the wheel in it, at most ten lines a turn", async () => {
    await open({ typing: true, modes: MOUSE });
    await wheel(-2);
    await wheel(1);
    expect(page.home.typed(1)).toEqual(["\x1b[<64;4;2M", "\x1b[<64;4;2M", "\x1b[<65;4;2M"]);
    await wheel(50);
    expect(page.home.typed(1)).toHaveLength(13);
    expect(page.home.got("scrollback")).toEqual([]);
  });

  it.each([
    ["it came up where nothing told of it", () => move(1, 1, { buttons: 0 })],
    ["the press was cancelled", () => fireEvent.pointerCancel(pre(), at(0, 0))],
    ["the pane lost it", () => fireEvent.lostPointerCapture(pre(), at(0, 0))],
  ])("never leaves a button down: %s", async (_, end) => {
    await open({ typing: true, modes: MOUSE });
    down(1, 1);
    end();
    up(1, 1);
    expect(page.home.typed(1)).toEqual(["\x1b[<0;2;2M", "\x1b[<0;2;2m"]);
  });

  it("lets go in the session it pressed, not the one you moved to", async () => {
    await open({ typing: true, modes: MOUSE });
    down(1, 1);
    await act(() => page.store.open(2));
    await push(["$ "], MOUSE, { session: 2 });
    up(1, 0);
    expect(typed(1)).toBe("\x1b[<0;2;2M\x1b[<0;2;2m");
    expect(typed(2)).toBe("");
  });

  it("keeps the browser's own menu, selection and paste out of the program's clicks", async () => {
    await open({ typing: true, modes: MOUSE });
    const kept = (type: string, init: MouseEventInit = {}) => !fireEvent(pre(), new MouseEvent(type, { bubbles: true, cancelable: true, ...init }));
    down(0, 0);
    expect([kept("mousedown"), kept("auxclick"), kept("contextmenu"), kept("mouseup", { button: 1 })]).toEqual([true, true, true, true]);
    expect([kept("mousedown", { shiftKey: true }), kept("contextmenu", { shiftKey: true })]).toEqual([false, false]);
    up(0, 0);
    await push(["a"], {});
    expect([kept("mousedown"), kept("contextmenu")]).toEqual([false, false]);
  });
});

describe("a doc or a file it mentions", () => {
  const link = (text: string) => [...document.querySelectorAll(".term-link")].find((e) => e.textContent === text)!;
  const tap = async (el: Element) => {
    fireEvent.pointerDown(el, at(0, 0));
    fireEvent.pointerUp(el, at(0, 0));
    fireEvent.click(el);
    await page.pass();
  };

  it("opens beside the session with a click, which isn't the terminal's", async () => {
    await open({ links: true, lines: ["wrote doc 8 and src/a.md"] });
    expect(opened).toEqual(["ask src/a.md"]);
    await tap(link("doc 8"));
    await tap(link("src/a.md"));
    expect(opened.slice(1)).toEqual(["doc 8", "file src/a.md"]);
    expect(typing()).toBe(false);
    // The click after a press elsewhere isn't one on the link.
    fireEvent.click(link("doc 8"));
    expect(opened).toHaveLength(3);
  });

  it("stays shut when the press selected text instead", async () => {
    await open({ links: true, lines: ["wrote doc 8"] });
    fireEvent.pointerDown(link("doc 8"), at(0, 0));
    getSelection()!.selectAllChildren(link("doc 8"));
    fireEvent.click(link("doc 8"));
    expect(opened).toEqual([]);
    getSelection()!.removeAllRanges();
    await tap(link("doc 8"));
    expect(opened).toEqual(["doc 8"]);
  });

  it("is only text elsewhere", async () => {
    await open({ lines: ["wrote doc 8"] });
    expect(link("doc 8")).toBeUndefined();
  });
});
