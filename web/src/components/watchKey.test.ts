import { createElement, type ComponentType } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionInfo } from "../proto";

// A server render has no subscriptions: the app's media queries and slots just say
// what they hold now.
vi.mock("react", async (real) => ({
  ...(await real<typeof import("react")>()),
  useSyncExternalStore: (_: unknown, now: () => unknown) => now(),
}));

// The keys each page on screen binds, and whether they're off.
type Off = boolean | ((key: string) => boolean);
const bound = new Map<string, { actions: Record<string, () => void>; off?: Off }>();
vi.mock("../lib/pageKeys", () => ({
  usePageKeys: (page: string, actions: Record<string, () => void>, opts: { off?: Off } = {}) =>
    void bound.set(page, { actions, off: opts.off }),
}));

const setWatch = vi.fn();
vi.mock("../store", async (real) => ({ ...(await real<typeof import("../store")>()), setWatch }));

/** Presses `key`: every page whose keys are on hears it. */
const press = (key: string) => {
  for (const { actions, off } of bound.values()) {
    if (!(typeof off === "function" ? off(key) : off)) actions[key]?.();
  }
};

const session = (id: number, board: number | null) =>
  ({
    id,
    name: `s${id}`,
    exited: null,
    chat: true,
    board,
    command: ["claude"],
    status: { agent: "claude", state: "working", summary: null, since_ms: 0, seq: 1 },
  }) as unknown as SessionInfo;

let store: typeof import("../store");
let SessionView: ComponentType<{ id: number; host?: string }>;
let Inbox: ComponentType<{ beside?: string | null }>;

beforeAll(async () => {
  vi.stubGlobal("localStorage", { getItem: () => null, setItem() {}, removeItem() {} });
  vi.stubGlobal("location", { hash: "", pathname: "/", search: "", host: "x", protocol: "http:" });
  const el = () => ({ dataset: {}, style: { setProperty() {}, removeProperty() {} }, setAttribute() {}, content: "" });
  vi.stubGlobal("document", {
    documentElement: el(),
    querySelector: el,
    querySelectorAll: () => [],
    addEventListener() {},
    removeEventListener() {},
  });
  vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: () => "" }));
  // A wide screen: the list, and the open session beside it.
  vi.stubGlobal("window", {
    innerWidth: 1500,
    matchMedia: () => ({ matches: true, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
  });
  store = await import("../store");
  SessionView = (await import("./SessionView")).SessionView;
  Inbox = (await import("./Inbox")).Inbox;
});

beforeEach(() => {
  bound.clear();
  setWatch.mockClear();
});

const load = (...sessions: SessionInfo[]) => Object.assign(store.useApp.getInitialState(), { sessions, openId: 1 });

describe("f with a session open beside the list (#577)", () => {
  const show = () => {
    renderToStaticMarkup(createElement(Inbox, { beside: "1" }));
    renderToStaticMarkup(createElement(SessionView, { id: 1 }));
  };

  it("watches the open session", () => {
    load(session(1, null), session(2, null));
    show();
    press("f");
    expect(setWatch.mock.calls).toEqual([[1, true, ""]]);
  });

  it("stops watching it when it's watched", () => {
    load(session(1, 5), session(2, null));
    show();
    press("f");
    expect(setWatch.mock.calls).toEqual([[1, false, ""]]);
  });
});

describe("the watch button on a session's row (#577)", () => {
  const buttons = () =>
    [...renderToStaticMarkup(createElement(Inbox)).matchAll(/<button[^>]*class="[^"]*row-watch[^>]*>/g)].map((m) => m[0]);

  it("is on every session's row, and says whether it's watched", () => {
    load(session(1, 5), session(2, null));
    const [one, two, ...rest] = buttons();
    expect(rest).toEqual([]);
    expect(one).toContain('aria-label="Watch s1"');
    expect(one).toContain('aria-pressed="true"');
    expect(two).toContain('aria-label="Watch s2"');
    expect(two).toContain('aria-pressed="false"');
  });
});
