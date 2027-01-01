// @vitest-environment happy-dom
// The app around its pages: which address shows what, on which layout, and the
// keys that work from anywhere.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "@testing-library/react";
import { agent, closePage, fireEvent, NOON, openPage, screen, type Page, type Size } from "./screen.testkit";
import { item } from "./store.testkit";

let page: Page;
// The DOM tells of a new address on a clock of its own, which the tests' doesn't move.
const realTimeout = globalThis.setTimeout;
const settle = async () => {
  for (let i = 0; i < 2; i++) {
    await act(() => new Promise<void>((done) => void realTimeout(done, 8)));
    await page.pass(20);
  }
};
interface Setup { size?: Size; at?: string; sessions?: object[]; queue?: object[]; box?: boolean; ready?: (p: Page) => void }
async function open({ size = "wide", at = "", sessions = [], queue, box, ready }: Setup = {}) {
  page = await openPage({ size, box });
  page.home.answers.list = { t: "sessions", sessions };
  page.home.answers.dump = { t: "text", text: "" };
  page.http["/api/themes"] = { body: [] };
  ready?.(page);
  await page.pass(5_000);
  if (queue) await page.push(page.home, { t: "queue", items: queue });
  location.hash = at;
  const { App } = await import("./App");
  await page.show(<App />);
  await settle();
}
const waits = (session: number) => ({ session, name: `s${session}`, status: agent(session, { status: { state: "needs_input" } }).status });
const go = async (hash: string) => {
  location.hash = hash;
  await settle();
};
const section = () => document.querySelector("nav.rail [aria-current], nav.tabbar [aria-current]")?.getAttribute("aria-label")?.split(",")[0];
const heading = () => document.querySelector("h1")?.textContent;
const pane = () => document.querySelector(".split-pane");
const dialog = (name: string) => screen.queryByRole("dialog", { name });

// The first import reads and compiles the whole app, which is slow with coverage
// on a busy machine: not on the first test's clock.
beforeAll(async () => void (await import("./App")), 60_000);
beforeEach(() => {
  // The browser's own: these pages only draw into it.
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => {
  closePage();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete (document as { startViewTransition?: unknown }).startViewTransition;
});

describe("each address", () => {
  const PAGES: [string, string, string][] = [
    // address, heading, section
    ["#/", "Home", "Home"], ["#/chat", "Chat", "Chat"], ["#/backlog", "Backlog", "Backlog"], ["#/backlog/new", "Write it down", "Backlog"],
    ["#/work", "Flow", "Flow"], ["#/work/features", "Backlog", "Backlog"], ["#/work/features/3", "Backlog", "Backlog"], ["#/work/watch", "Home", "Home"],
    ["#/jobs", "Jobs", "Jobs"], ["#/jobs/new", "New job", "Jobs"], ["#/job/news", "news", "Jobs"], ["#/job/%E0%A4%A", "Jobs", "Jobs"],
    ["#/memory", "Memory", "Memory"], ["#/memory/check-up", "Memory", "Memory"], ["#/memory/review", "Memory", "Memory"], ["#/memory/docs", "Memory", "Memory"], ["#/memory/docs/3", "", "Memory"], ["#/memory/wiki", "Memory", "Memory"],
    ["#/history", "History", "History"], ["#/history/search", "History", "History"], ["#/history/supervisor", "History", "History"], ["#/history/reports", "History", "History"], ["#/report/7", "Report", "History"],
    ["#/settings", "Settings", "Settings"], ["#/settings/connections", "Settings", "Settings"], ["#/settings/connections@box", "Settings", "Settings"],
    ["#/nowhere", "Home", "Home"],
  ];

  // A test each: one that times out keeps running, and breaks those after it.
  it.each(PAGES)("%s shows its page, in its section", async (hash, title, where) => {
    await open({ size: "desktop" });
    await go(hash);
    expect(section()).toBe(where);
    expect(page.text()).toContain(title);
  });

  it("is headed by its section's name on every tab", async () => {
    await open({ size: "desktop" });
    const wrong: string[] = [];
    for (const [hash, name] of [
      ["#/backlog", "Backlog"], ["#/jobs", "Jobs 0"], ["#/settings", "Settings"], ["#/settings/connections", "Settings"],
      ["#/work", "Flow"], ["#/work/features", "Backlog"], ["#/work/watch", "Home"],
      ["#/memory", "Memory"], ["#/memory/review", "Memory"], ["#/memory/wiki", "Memory"], ["#/memory/docs", "Memory"],
      ["#/history", "History"], ["#/history/supervisor", "History"], ["#/history/reports", "History"],
    ]) {
      await go(hash);
      const at = document.querySelector("h1")?.textContent;
      if (at !== name) wrong.push(`${hash}: ${at}`);
    }
    expect(wrong).toEqual([]);
  });

  it("that moved is changed in place", async () => {
    await open({ size: "desktop" });
    await go("#/docs");
    expect(page.hash()).toBe("#/memory/docs");
  });

  it("shows a session, its changes, a chat and a chat that ended", async () => {
    await open({ size: "desktop", sessions: [agent(1, { name: "login" }), agent(2, { name: "talk", kind: "chat" })] });
    await go("#/s/1");
    expect(page.home.got("attach").at(-1)).toMatchObject({ session: 1 });
    expect(section()).toBe("Home");
    page.http["/api/review/1"] = { body: { root: "/r", branch: "fix-login", files: [], omitted: 0 } };
    await go("#/s/1/review");
    expect(page.text()).toContain("fix-login");
    await go("#/s/2");
    // A chat opens in Chat however you got to it.
    expect(page.hash()).toBe("#/chat/2");
    expect(section()).toBe("Chat");
    await go("#/review");
    expect(section()).toBe("Home");
    await go("#/start");
    expect(page.text()).toContain("Start agents");
    await go("#/new");
    expect(document.querySelector(".composer, .launcher")).toBeTruthy();
  });

  it("of a thing on another machine picks that machine", async () => {
    await open({ size: "desktop", box: true });
    await go("#/backlog/3@box");
    expect(page.state().picked).toBe("box");
    await go("#/job/news@box");
    expect(page.state().jobsPicked).toBe((await import("./lib/fleet")).ALL);
    await go("#/jobs");
    page.store.pickJobsHost("");
    await go("#/job/other@box");
    expect(page.state().jobsPicked).toBe("box");
  });
});

describe("before it can work", () => {
  it("pairs, or says it's out of date, with both sides", async () => {
    await open();
    page.store.useApp.setState({ status: "outdated", mismatch: { daemon: 3, app: 4 } as never });
    await page.pass();
    expect(page.text()).toContain("daemon speaks 3, this app speaks 4");
    const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
    await page.click("Try again");
    expect(reload).toHaveBeenCalled();
    page.store.useApp.setState({ mismatch: null });
    await page.pass();
    expect(page.text()).toContain("valk upgrade --local");
    page.store.useApp.setState({ status: "unpaired" });
    await page.pass();
    expect(page.text()).toContain("isn't paired anymore");
    expect(document.querySelector("nav")).toBeNull();
  });

  it("asks for this machine's theme packs each time it connects", async () => {
    await open();
    const asked = () => page.asked.filter((a) => a.path === "/api/themes").length;
    expect(asked()).toBe(1);
    page.http["/api/themes"] = { status: 404 };
    await page.drop(page.home);
    page.store.reconnect();
    await page.pass(200);
    expect(asked()).toBe(2);
  });
});

describe("the layout", () => {
  it("has tabs on a phone's top pages only, and a rail on a desktop", async () => {
    await open({ size: "phone" });
    const chrome = () => [!!document.querySelector(".tabbar"), !!document.querySelector(".rail")];
    expect(chrome()).toEqual([true, false]);
    expect(document.documentElement.className).toContain("with-tabs");
    await go("#/backlog/new");
    expect(chrome()).toEqual([false, false]);
    expect(document.documentElement.dataset.page).toBe("item");
    await page.resize("wide");
    expect(chrome()).toEqual([false, true]);
  });

  it("has the list beside what's open when there's room", async () => {
    await open({ sessions: [agent(1, { name: "login" })], at: "#/new" });
    expect(pane()!.querySelector(".home-pane")).toBeTruthy();
    await go("#/s/1");
    expect(pane()!.querySelector(".session")).toBeTruthy();
    expect(screen.getAllByRole("heading", { level: 1 }).length).toBeGreaterThan(1);
    page.http["/api/review/1"] = { body: { root: "/r", branch: "fix-login", files: [], omitted: 0 } };
    await go("#/s/1/review");
    expect(pane()!.textContent).toContain("fix-login");
    await go("#/review");
    expect(pane()).toBeTruthy();
    await go("#/start");
    expect(dialog("Start agents") ?? screen.queryByText("Start agents")).toBeTruthy();
    await go("#/backlog/new");
    expect(document.querySelector(".split-side")!.textContent).toContain("Write it down");
    await page.resize("desktop");
    expect(document.querySelector(".split")).toBeNull();
  });

  it("puts the keyboard on a new page's heading, unless it's in a field", async () => {
    await open({ size: "desktop" });
    expect(document.activeElement).toBe(document.body);
    await go("#/backlog");
    expect(document.activeElement!.textContent).toBe("Backlog");
    await go("#/history/search");
    expect(document.activeElement!.tagName).toBe("INPUT");
  });

  it("moves between pages as it's going deeper or back, but at once for a key", async () => {
    await open({ size: "desktop" });
    (await import("./lib/input")).trackInput();
    const real = window.matchMedia;
    vi.stubGlobal("matchMedia", (q: string) => (q.includes("reduced-motion") ? { ...real(q), matches: false, addEventListener() {}, removeEventListener() {} } : real(q)));
    const kinds: (string | undefined)[] = [];
    (document as { startViewTransition?: unknown }).startViewTransition = (f: () => void) => {
      kinds.push(document.documentElement.dataset.vt);
      f();
      const done = Promise.resolve();
      return { finished: done, ready: done, updateCallbackDone: done, skipTransition() {} };
    };
    await page.user.click(screen.getByRole("button", { name: "Backlog" }));
    await settle();
    expect(heading()).toBe("Backlog");
    await page.user.click(screen.getByRole("button", { name: "New item" }));
    await settle();
    await page.user.click(screen.getByRole("button", { name: "Backlog" }));
    await settle();
    expect(kinds).toEqual(["fade", "forward", "back"]);
    const taps = kinds.length;
    await page.press("gh");
    await settle();
    expect(heading()).toBe("History");
    expect(kinds).toHaveLength(taps);
  });
});

describe("beside the list", () => {
  it("shows the composer when nothing waits, and puts the keyboard on what opens", async () => {
    await open({ sessions: [agent(1)] });
    expect(pane()!.querySelector(".home-pane")).toBeTruthy();
    await go("#/s/1");
    expect(pane()!.contains(document.activeElement)).toBe(true);
    // Leaving it stops watching it.
    await go("#/backlog");
    expect(page.state().openId).toBeNull();
  });
});

describe("what waits on you", () => {
  it("opens in the empty pane, and the next once a button answered it", async () => {
    await open({ sessions: [agent(1), agent(2), agent(3)], queue: [waits(2), waits(3)] });
    await settle();
    expect(page.hash()).toBe("#/s/2");
    const choices = [{ n: 1, label: "Yes", selected: true }, { n: 2, label: "No", selected: false }];
    await act(async () => void page.store.answer(2, choices, choices[0]));
    await page.push(page.home, { t: "queue", items: [waits(3)] });
    await settle();
    expect(page.hash()).toBe("#/s/3");
    // One you opened stays.
    await go("#/s/1");
    await act(async () => void page.store.answer(1, choices, choices[0]));
    await page.push(page.home, { t: "queue", items: [waits(2)] });
    await settle();
    expect(page.hash()).toBe("#/s/1");
  });

  it("opens for a finished turn that left you something too", async () => {
    await open({ sessions: [agent(1), agent(2, { stand: "needs_you", status: { state: "idle" } })] });
    await page.push(page.home, { t: "queue", items: [], moves: [{ kind: "merge", text: "merge PR #7", what: "", door: { to: "pr", url: "u" }, from: ["k"], sessions: [2], last_ms: NOON }] });
    await settle();
    expect(page.hash()).toBe("#/s/2");
  });

  it("stays with you after a typed reply (#760)", async () => {
    await open({ sessions: [agent(1), agent(2), agent(3)], queue: [waits(2), waits(3)] });
    await settle();
    expect(page.hash()).toBe("#/s/2");
    const choices = [{ n: 1, label: "Yes", selected: true }, { n: 2, label: "No", selected: false }];
    await act(async () => void page.store.answer(2, choices, choices[0]));
    await settle();
    // A button, then words, before it stopped waiting: the words are the last answer.
    await act(async () => void page.store.sendMessage("use pnpm"));
    await page.push(page.home, { t: "queue", items: [waits(3)] });
    await settle();
    expect(page.hash()).toBe("#/s/2");
  });

  it("leaves the composer you're typing in on Home", async () => {
    await open({ sessions: [agent(1), agent(2)] });
    const field = pane()!.querySelector("textarea")!;
    await page.fill(field, "half a task");
    await page.push(page.home, { t: "queue", items: [waits(2)] });
    await settle();
    expect(page.hash()).toBe("#/new");
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("half a task");
  });

  it("doesn't take you from what you're typing", async () => {
    await open({ sessions: [agent(1), agent(2)], queue: [waits(1)] });
    await settle();
    expect(page.hash()).toBe("#/s/1");
    const field = document.createElement("textarea");
    field.value = "half a";
    pane()!.appendChild(field);
    field.focus();
    page.store.useApp.setState({ pressed: "1" });
    await page.push(page.home, { t: "queue", items: [waits(2)] });
    await settle();
    expect(page.hash()).toBe("#/s/1");
    field.remove();
  });

  it("doesn't leave Home for a chat, or on a narrow window", async () => {
    await open({ sessions: [agent(1, { kind: "chat" })], queue: [waits(1)] });
    await settle();
    expect(page.hash()).toBe("");
    closePage();
    await open({ size: "desktop", sessions: [agent(1)], queue: [waits(1)] });
    await settle();
    expect(page.hash()).toBe("");
  });

  it("is counted in the tab's title", async () => {
    await open({ size: "desktop", sessions: [agent(1)], queue: [waits(1)] });
    expect(document.title).toContain("1");
    await page.push(page.home, { t: "queue", items: [] });
    expect(document.title).not.toContain("1");
  });
});

describe("the browser tab's name (#725)", () => {
  it("is the page's, or the thing open on it, with the count in front", async () => {
    await open({ size: "desktop", sessions: [agent(1, { name: "login" })], queue: [waits(1)], at: "#/backlog" });
    expect(document.title).toBe("(1) Backlog · Valkyrie");
    await go("#/memory/skills");
    expect(document.title).toBe("(1) Skills · Valkyrie");
    await go("#/s/1");
    expect(document.title).toBe("(1) login · Valkyrie");
    await go("#/s/1/review");
    expect(document.title).toBe("(1) Changes in login · Valkyrie");
    await go("#/job/news");
    expect(document.title).toBe("(1) news · Valkyrie");
    await page.push(page.home, { t: "items", items: [item(483, { number: 461, project: "/r/valkyrie", title: "Login loops" })] });
    await go("#/backlog/483");
    expect(document.title).toBe("(1) #461 Login loops · Valkyrie");
  });
});

describe("an item's address (#725)", () => {
  const ITEMS = [item(483, { number: 461, project: "/r/valkyrie", title: "Login loops" }), item(461, { number: 3, project: "/r/other", title: "Not this one" })];

  it("by its old id opens the same item, and shows its number, without a step in the history", async () => {
    await open({ size: "desktop", at: "#/backlog/483" });
    expect(page.hash()).toBe("#/backlog/483");
    const steps = history.length;
    await page.push(page.home, { t: "items", items: ITEMS });
    await settle();
    expect([heading(), page.hash(), history.length]).toEqual(["Edit #461", "#/backlog/valkyrie/461", steps]);
  });

  it("by its number opens it once its host's items are here", async () => {
    await open({ size: "desktop", at: "#/backlog/valkyrie/461" });
    await page.push(page.home, { t: "items", items: ITEMS });
    await settle();
    expect([heading(), screen.getByDisplayValue("Login loops").tagName, page.hash()]).toEqual(["Edit #461", expect.any(String), "#/backlog/valkyrie/461"]);
  });

  it("follows the item to another repository while it's open", async () => {
    await open({ size: "desktop", at: "#/backlog/valkyrie/461" });
    await page.push(page.home, { t: "items", items: ITEMS });
    await settle();
    await page.push(page.home, { t: "items", items: [{ ...ITEMS[0], number: 4, project: "/r/other" }, ITEMS[1]] });
    await settle();
    expect([heading(), page.hash()]).toEqual(["Edit #4", "#/backlog/other/4"]);
  });
});

describe("where a session was opened (#749)", () => {
  const LOGIN = item(483, { number: 461, project: "/r/valkyrie", title: "Login loops", sessions: [1] });
  const backTo = (name: string) => screen.queryByRole("button", { name: `Back to ${name}` });
  const from = async (at: string, setup: Setup = {}) => {
    await open({ sessions: [agent(1), agent(2), agent(3)], queue: [waits(2)], at, ready: (p) => void (p.home.answers.items = { t: "items", items: [LOGIN] }), ...setup });
    await page.push(page.home, { t: "items", items: [LOGIN] });
    await settle();
    await go("#/s/1");
  };

  // Its address, what Back calls it, the section lit.
  const comesBack = async (at: string, label: string, lit: string) => {
    for (const leave of [() => page.click(`Back to ${label}`), () => page.press("q")]) {
      await from(at);
      expect(document.querySelector(".split")).toBeNull();
      expect(document.querySelector(".page.session")).toBeTruthy();
      expect(section()).toBe(lit);
      expect(backTo(label)!.textContent).toBe(label);
      await leave();
      await settle();
      expect([page.hash(), section()]).toEqual([at, lit]);
      closePage();
    }
  };
  it("from Flow", () => comesBack("#/work", "Flow", "Flow"));
  it("from Features", () => comesBack("#/work/features/483", "Features", "Backlog"));
  it("from Watch", () => comesBack("#/work/watch", "Watch", "Home"));
  it("from Backlog", () => comesBack("#/backlog", "Backlog", "Backlog"));
  it("from an item", () => comesBack("#/backlog/valkyrie/461", "#461", "Backlog"));
  it("from any other section", async () => {
    await comesBack("#/jobs", "Jobs", "Jobs");
    await comesBack("#/memory/skills", "Skills", "Memory");
    await comesBack("#/history/reports", "Reports", "History");
  });

  it("from a new item's form goes to the board, not a blank form", async () => {
    await from("#/backlog/new");
    await page.click("Back to Backlog");
    await settle();
    expect(page.hash()).toBe("#/backlog");
  });

  it("from Home keeps the list beside it, and goes Home", async () => {
    // Nothing waits: Home would open a waiting session by itself (#248).
    await from("#/new", { queue: [] });
    expect(pane()!.querySelector(".session")).toBeTruthy();
    expect(section()).toBe("Home");
    await page.press("q");
    await settle();
    expect(page.hash()).toBe("#/");
  });

  it("isn't known on a link straight to it, or after a reload", async () => {
    await open({ sessions: [agent(1)], at: "#/s/1" });
    expect(pane()!.querySelector(".session")).toBeTruthy();
    closePage();
    await from("#/work");
    const { stamped } = await import("./lib/origin");
    expect(stamped()?.label).toBe("Flow");
    // The browser keeps the entry's state over a reload; the app that reads it is new.
    const state = history.state;
    closePage();
    vi.resetModules();
    history.replaceState(state, "", "#/s/1");
    expect((await import("./lib/origin")).stamped()).toBeUndefined();
    await open({ sessions: [agent(1)], at: "#/s/1" });
    expect(section()).toBe("Home");
    await page.press("q");
    expect(page.hash()).toBe("#/");
  });

  it("holds while you step between sessions and read the changes", async () => {
    await from("#/work");
    page.http["/api/review/2"] = { body: { root: "/r", branch: "fix-login", files: [], omitted: 0 } };
    await act(async () => location.replace("#/s/2"));
    await settle();
    await go("#/s/2/review");
    expect([document.querySelector(".split"), section()]).toEqual([null, "Flow"]);
    await page.click("Back");
    await settle();
    await page.click("Back to Flow");
    await settle();
    expect(page.hash()).toBe("#/work");
  });

  it("stays with each session in the browser's history", async () => {
    await from("#/work");
    const flow = history.state;
    await go("#/");
    await go("#/s/3");
    const home = history.state;
    // As the browser's Back and Forward do: the address, and what was kept on its entry.
    const step = async (hash: string, state: unknown) => {
      history.replaceState(state, "", hash);
      await act(async () => void window.dispatchEvent(new HashChangeEvent("hashchange", { oldURL: `${location.origin}/#/work`, newURL: location.href })));
      await settle();
    };
    await step("#/s/1", flow);
    expect(backTo("Flow")).toBeTruthy();
    await step("#/s/3", home);
    expect(backTo("Flow")).toBeNull();
    expect(section()).toBe("Home");
  });

  it("is where you land once it's closed, or ends by itself", async () => {
    await from("#/work");
    await page.click("Session menu");
    await page.click("Close", "menuitem");
    await page.click(/Tap again/, "menuitem");
    await settle();
    expect(page.hash()).toBe("#/work");
    closePage();
    await from("#/work");
    page.store.useApp.setState({ openGone: true });
    await settle();
    expect(page.hash()).toBe("#/work");
  });

  it("leaves a phone's Back as it was", async () => {
    await from("#/work", { size: "phone" });
    expect(backTo("Flow")).toBeNull();
    expect(screen.getByRole("button", { name: "Back" })).toBeTruthy();
  });
});

describe("where a session leads (#752)", () => {
  const WEB = (id: number, more: object) => item(id, { number: id, project: "/r/web", title: `T${id}`, status: "open", boot: 1, ...more });
  const ITEMS = [
    WEB(20, { title: "Pairing" }),
    WEB(21, { parent: 20, sessions: [1, 2], title: "Codes" }),
    WEB(22, { filed_by: [1, 1] }),
    item(30, { number: 30, project: "/r/api", title: "Elsewhere", status: "open", boot: 1, sessions: [3] }),
  ];
  // A browser's new entry has no state; happy-dom gives it the last one's.
  // An item's address by id turns into one by number, on the same entry: both end alike.
  let kept = new Map<unknown, string | undefined>();
  const entry = () => location.hash.split("/").at(-1);
  const fresh = () => {
    if (history.state && kept.get(history.state) !== entry()) history.replaceState(null, "", location.hash);
  };
  const keepState = () => void kept.set(history.state, entry());
  afterEach(() => {
    window.removeEventListener("hashchange", fresh);
    window.removeEventListener("hashchange", keepState);
  });
  const start = async (keep: Record<string, string> = {}, size: Size = "wide") => {
    kept = new Map();
    window.addEventListener("hashchange", fresh);
    await open({
      size,
      sessions: [agent(1), agent(2), agent(3)],
      at: "#/s/1",
      ready: (p) => {
        p.home.answers.items = { t: "items", items: ITEMS };
        p.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [], on: true };
        for (const [k, v] of Object.entries({ "valk.sessionWork.open": "1", ...keep })) p.local.setItem(k, v);
      },
    });
    await page.push(page.home, { t: "items", items: ITEMS });
    await act(async () => page.store.useApp.setState({ boot: 1 }));
    await settle();
    keepState();
    window.addEventListener("hashchange", keepState);
  };
  const press = async (name: string | RegExp) => {
    await page.user.click(screen.getByRole("button", { name }));
    await settle();
  };
  const backTo = () => screen.queryByRole("button", { name: "Back to s1" });
  const comesBack = async (at: string, lit: string) => {
    expect([page.hash(), section(), !!backTo()]).toEqual([at, lit, true]);
    await page.press("q");
    await settle();
    expect([page.hash(), section()]).toEqual(["#/s/1", "Home"]);
  };
  let scrolled: Element[] = [];
  beforeEach(() => {
    scrolled = [];
    vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(function (this: Element) {
      scrolled.push(this);
    });
  });

  it("See in Flow picks its item, in view, in Rows and in Tiles", async () => {
    await start();
    await press("See in Flow");
    const row = document.querySelector(".flow .flow-branch.picked")!;
    expect(row.getAttribute("data-item")).toBe("21");
    expect(scrolled).toContain(row);
    await comesBack("#/work", "Flow");
    closePage();
    await start({ "valk.flow.tiles": "1" });
    await press("See in Flow");
    // Two agents are on it: this session's tile.
    const tile = document.querySelector(".flow-tiles .flow-tile.picked")!;
    expect(tile.getAttribute("data-tile")).toBe("21:1");
    expect(scrolled).toContain(tile);
    await comesBack("#/work", "Flow");
  });

  it("shows an item the repository filter hides, and keeps the filter", async () => {
    await start({ "valk.backlog.repo": "/r/api" });
    await press("See in Flow");
    expect(document.querySelector(".flow .picked")?.getAttribute("data-item")).toBe("21");
    expect(page.local.getItem("valk.backlog.repo")).toBe("/r/api");
  });

  it("'part of' opens the feature in Features, other items in Backlog", async () => {
    await start();
    await press(/^part of/);
    expect(document.querySelector(".feature h2")?.textContent).toBe("Pairing");
    await comesBack("#/work/features/20", "Backlog");
    await press(/^related/);
    await comesBack("#/backlog/web/22", "Backlog");
    // The item closed beside the board, the way back stays.
    await press(/^related/);
    await page.press("{Escape}");
    await settle();
    expect([page.hash(), !!backTo()]).toEqual(["#/backlog", true]);
  });

  it("the button goes back too, on a phone as well", async () => {
    for (const size of ["wide", "phone"] as Size[]) {
      await start({}, size);
      await press("See in Flow");
      await press("Back to s1");
      expect(page.hash()).toBe("#/s/1");
      closePage();
    }
    await start();
  });

  it("no way back to it when you open Flow or Features yourself", async () => {
    await start();
    for (const at of ["#/work", "#/work/features", "#/backlog"]) {
      await go(at);
      expect(backTo()).toBeNull();
      await page.press("q");
      await settle();
      expect(page.hash()).toBe("#/");
      await go("#/s/1");
    }
    // Nor from Flow to another section.
    await press("See in Flow");
    await go("#/work/features");
    expect(backTo()).toBeNull();
  });

  it("a session opened from there goes back to Flow, then to the first", async () => {
    await start();
    await press("See in Flow");
    await go("#/s/3");
    await page.click("Back to Flow");
    await settle();
    await comesBack("#/work", "Flow");
  });
});

describe("a session that ended", () => {
  it("takes its page with it once it leaves the list", async () => {
    await open({ size: "desktop", sessions: [agent(1)], at: "#/s/1" });
    page.store.useApp.setState({ openGone: true });
    await settle();
    expect(page.hash()).toBe("#/");
  });
});

describe("the keys that work anywhere", () => {
  const alt = (key: string, code: string) => page.press(`{Alt>}[${code}]{/Alt}`).then(() => key);

  it("g and a letter go to a section, when you aren't typing", async () => {
    await open({ size: "desktop" });
    for (const [key, hash] of [["b", "#/backlog"], ["w", "#/work"], ["j", "#/jobs"], ["m", "#/memory"], ["h", "#/history"], ["c", "#/chat"], ["i", "#/"]]) {
      (document.activeElement as HTMLElement).blur();
      await page.press(`g${key}`);
      await settle();
      expect([key, page.hash()]).toEqual([key, hash]);
    }
    // On a page with no keys of its own.
    await go("#/settings");
    await page.press("gx");
    await page.press("b");
    expect(page.hash()).toBe("#/settings");
    await page.press("g");
    await page.pass(1_600);
    await page.press("b");
    expect(page.hash()).toBe("#/settings");
    await go("#/history/search");
    await page.press("gb");
    expect(page.hash()).toBe("#/history/search");
  });

  it("Ctrl+K opens the palette and shuts it", async () => {
    await open({ size: "desktop" });
    await page.press("{Control>}k{/Control}");
    expect(dialog("Command palette")).toBeTruthy();
    await page.press("{Control>}k{/Control}");
    expect(dialog("Command palette")).toBeNull();
    await page.press("{Control>}k{/Control}");
    await page.press("keyboard shortcuts{Enter}");
    await settle();
    expect(dialog("Command palette")).toBeNull();
    expect(dialog("Keyboard shortcuts")).toBeTruthy();
    page.store.useApp.setState({ status: "unpaired" });
    await page.pass();
    expect(dialog("Keyboard shortcuts")).toBeNull();
    expect(document.documentElement.className).not.toContain("with-rail");
    // Nor is either there once it's paired again.
    page.store.useApp.setState({ status: "open" });
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    await page.press("{Control>}k{/Control}");
    fireEvent.keyDown(document.activeElement!, { key: "k", code: "KeyK", ctrlKey: true, repeat: true });
    expect(dialog("Command palette")).toBeTruthy();
    page.store.useApp.setState({ status: "unpaired" });
    await page.pass();
    page.store.useApp.setState({ status: "open" });
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("g is the page's own on a session's changes", async () => {
    await open({ size: "desktop", sessions: [agent(1)] });
    page.http["/api/review/1"] = { body: { root: "/r", branch: "fix-login", files: [], omitted: 0 } };
    await go("#/s/1/review");
    await page.press("gb");
    expect(page.hash()).toBe("#/s/1/review");
  });

  it("? opens the shortcuts of this page, and shuts them", async () => {
    await open({ size: "desktop", at: "#/backlog" });
    await page.press("?");
    expect(dialog("Keyboard shortcuts")!.textContent).toContain("Backlog");
    await page.press("?");
    expect(dialog("Keyboard shortcuts")).toBeNull();
  });

  it("Alt steps through sessions, to who needs you, and back", async () => {
    await open({ size: "desktop", sessions: [agent(1), agent(2), agent(3)], queue: [waits(3)] });
    await alt("j", "KeyJ");
    const first = page.hash();
    expect(first).toMatch(/^#\/s\/\d$/);
    await settle();
    const stepped = vi.spyOn(location, "replace");
    await alt("n", "KeyN");
    // One place in the browser's history, not a trail.
    expect(stepped).toHaveBeenCalledWith("#/s/3");
    await settle();
    expect(page.hash()).toBe("#/s/3");
    await alt("p", "KeyP");
    await settle();
    expect(page.hash()).toBe(first);
  });

  const move = (sessions: number[], last_ms = NOON) => ({ kind: "merge", text: `merge PR #${sessions}`, what: "", door: { to: "pr", url: "u" }, from: ["k"], sessions, last_ms });

  it("Alt+N goes through everyone once, says who was skipped, and goes back to them", async () => {
    const needs = { stand: "needs_you", status: { state: "idle" } };
    await open({ size: "desktop", sessions: [agent(1, { stand: "working" }), agent(2, needs), agent(3, needs), agent(4, { stand: "blocked", status: { state: "blocked" } })] });
    await page.push(page.home, { t: "queue", items: [{ ...waits(4), status: agent(4, { status: { state: "blocked" } }).status }], moves: [move([3], NOON - 9), move([2], NOON - 5)] });
    for (const at of ["#/s/4", "#/s/3", "#/s/2"]) {
      await alt("n", "KeyN");
      await settle();
      expect(page.hash()).toBe(at);
      // Read, a blocked one leaves the queue; it still needs you.
      await page.push(page.home, { t: "queue", items: [], moves: [move([3], NOON - 9), move([2], NOON - 5)] });
    }
    // One is answered.
    await page.push(page.home, { t: "queue", items: [], moves: [move([3])] });
    page.store.useApp.setState({ sessions: page.state().sessions.map((s) => (s.id === 2 ? { ...s, stand: "working" as const } : s)) });
    await alt("n", "KeyN");
    await settle();
    expect(page.hash()).toBe("#/everyone");
    expect(heading()).toBe("That is everyone for now");
    expect(page.text()).toContain("You skipped 2. They still need you.");
    expect([...document.querySelectorAll(".everyone-list li")].map((l) => l.textContent)).toEqual(["s1", "s2"]);
    await alt("n", "KeyN");
    await settle();
    expect(page.hash()).toBe("#/s/3");
    await alt("n", "KeyN");
    await settle();
    expect(page.hash()).toBe("#/s/4");
  });

  it("a phone goes through them with Skip (#761)", async () => {
    const needs = { stand: "needs_you", status: { state: "idle" } };
    await open({ size: "phone", at: "#/s/2", sessions: [agent(1), agent(2, needs), agent(3, needs)] });
    await page.push(page.home, { t: "queue", items: [], moves: [move([2], NOON - 9), move([3], NOON - 5)] });
    expect(page.text()).toContain("Then s3");
    await page.user.click(screen.getByRole("button", { name: "Skip" }));
    await settle();
    expect(page.hash()).toBe("#/s/3");
    expect(page.text()).toContain("Last one");
    await page.user.click(screen.getByRole("button", { name: "Skip" }));
    await settle();
    expect(page.hash()).toBe("#/everyone");
    expect(page.text()).toContain("You skipped 2. They still need you.");
  });

  it("Alt+N ends with nothing needing you once all are answered, and Alt+H goes home", async () => {
    await open({ size: "desktop", sessions: [agent(1), agent(3)], queue: [waits(3)] });
    await alt("n", "KeyN");
    await settle();
    await page.push(page.home, { t: "queue", items: [] });
    await alt("n", "KeyN");
    await settle();
    expect(heading()).toBe("Nothing needs you");
    await alt("h", "KeyH");
    await settle();
    expect(page.hash()).toBe("#/");
    // Nobody at all: you stay, and it says so.
    await alt("n", "KeyN");
    await settle();
    expect(page.hash()).toBe("#/");
    expect(page.text()).toContain("No agent needs you · 2 still working");
  });

  it("leave Esc to the phone's More menu while it's open (#806)", async () => {
    await open({ size: "phone", at: "#/settings" });
    await page.click("More");
    await page.press("{Escape}");
    expect(screen.queryByRole("list", { name: "More" })).toBeNull();
    expect(page.hash()).toBe("#/settings");
  });

  it("do nothing on a phone", async () => {
    await open({ size: "phone", sessions: [agent(1)], at: "#/settings" });
    await page.press("gb?{Control>}k{/Control}");
    await alt("j", "KeyJ");
    expect(page.hash()).toBe("#/settings");
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

it("shows a waiting record's card in the pane", async () => {
  await open({ sessions: [] });
  await page.push(page.home, { t: "proposals", items: [{ id: 5, project: "/r/api", title: "Tabs, not spaces", body: "Since Tuesday.", kind: "decision", status: "proposed", created: NOON / 1000 - 60, updated: 7, provenance: { by: "claude" }, fresh: { confirmed: 0 } }] });
  await settle();
  expect(pane()!.textContent).toContain("Tabs, not spaces");
  expect(item(1)).toBeTruthy();
});

it("keeps the composer in the pane, and the badge off, with only offers to start, which aren't listed (#794)", async () => {
  await open({ sessions: [] });
  await page.push(page.home, { t: "items", items: [], launches: [{ id: 3, project: "/r/api", item: 30, number: 12, title: "Login", agent: "codex", why: "next", made: NOON / 1000 }] });
  await settle();
  expect(pane()!.textContent).toContain("What's next?");
  expect(document.title).toBe("Home · Valkyrie");
  expect(document.querySelector(".nav-badge")).toBeNull();
  expect(document.querySelector(".attn-row")).toBeNull();
});
