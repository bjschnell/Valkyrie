import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { SessionInfo } from "../proto";
import type { Screen } from "../lib/screen";

// A server render has no subscriptions: the app's media queries and slots just say
// what they hold now.
vi.mock("react", async (real) => ({
  ...(await real<typeof import("react")>()),
  useSyncExternalStore: (_: unknown, now: () => unknown) => now(),
}));

// The session page rendered over real recorded prompts (backlog #585): its
// buttons sit in the dock, under a chat scrolled anywhere, so the dock itself
// has to say what they answer.
const fixture = (name: string) =>
  readFileSync(new URL(`../../../crates/valkyrie-agents/tests/fixtures/${name}`, import.meta.url), "utf8").split("\n");

const screen = (lines: string[]) =>
  ({
    cols: 200,
    rows: lines.map((text, y) => ({ y, spans: [{ text }] })),
    cursor: { x: 0, y: 0, visible: false },
    modes: {},
    title: null,
  }) as unknown as Screen;

const info = (chat: boolean) =>
  ({
    id: 1,
    name: "s1",
    exited: null,
    chat,
    status: { agent: "claude", state: "needs_input", ask: "question", summary: "from the daemon", since_ms: 0, seq: 1 },
  }) as unknown as SessionInfo;

let store: typeof import("../store");
let view: typeof import("./SessionView");

beforeAll(async () => {
  const kept = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => kept.get(k) ?? null,
    setItem: (k: string, v: string) => void kept.set(k, v),
    removeItem: (k: string) => void kept.delete(k),
  });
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
  vi.stubGlobal("window", {
    innerWidth: 390,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
  });
  store = await import("../store");
  view = await import("./SessionView");
});

/** The dock's markup. A server render reads the store's initial state. */
function dock(lines: string[]): string {
  Object.assign(store.useApp.getInitialState(), { sessions: [info(true)], openId: 1, screen: screen(lines) });
  const html = renderToStaticMarkup(createElement(view.SessionView, { id: 1 }));
  return html.slice(html.indexOf('<footer class="dock"'));
}

describe("the session dock's question", () => {
  it.each([
    ["claude_question.txt", "How should the release branch go out?", "Push main + tag"],
    ["claude_question_tabs.txt", "so should I commit and push to origin (github.com/bjschnell/Valkyrie)?", "Commit and push"],
    ["claude_multiselect.txt", "Which fruits?", "Apple"],
    ["claude_permission_bash.txt", "touch acc.txt", "Yes"],
  ])("%s: sits above its options", (name, question, option) => {
    const html = dock(fixture(name));
    expect(html).toContain(question);
    expect(html.indexOf(question)).toBeLessThan(html.indexOf(option));
  });
});
