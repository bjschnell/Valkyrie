// A screen drawn in a DOM for its tests, over the store and the fake daemons of
// store.testkit.ts. A test finds things as a person does (a button by its name, a
// field by its label), clicks and types, and reads what's on the page and what
// the daemons were sent. A test file starts with `// @vitest-environment happy-dom`,
// and can't share its name with a `.test.ts`: `tsc` would skip it.
import { act, cleanup, configure, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import type { ReactElement } from "react";
import { vi } from "vitest";
import { start, stop, type Daemon, type World } from "./store.testkit";

export { fireEvent, screen, within };

/** Noon, so that "today" and "yesterday" hold in every time zone. */
export const NOON = new Date(2026, 0, 15, 12).getTime();

/** A session as `list` gives it, working until told otherwise; `status` is merged in. */
export const agent = (id: number, { status = {}, ...more }: { status?: object; [k: string]: unknown } = {}) => ({
  id, name: `s${id}`, command: ["claude"], cwd: "/home/u/repos/api", pid: 1, created_unix: NOON / 1000 - 600, title: null, clients: 0, exited: null, last_input_ms: 0, ...more,
  status: { agent: "claude", state: "working", ask: null, summary: null, since_ms: NOON - 300_000, seq: 1, seen: true, hooked: true, ...status },
});

/** A `screen` push's update: these lines, all of them. */
export const grid = (lines: string[]) => ({
  full: true, size: { cols: 80, rows: lines.length }, rows: lines.map((text, y) => ({ y, spans: [{ x: 0, text }] })),
  cursor: { x: 0, y: 0, visible: true, shape: "block" }, modes: {}, title: null,
});

/** Enter picking the word an input method is composing, or Escape dropping it, as
 * Chrome and Firefox report it and then as Safari does. */
export const pickWord = (field: Element, key: "Enter" | "Escape" = "Enter") => {
  fireEvent.keyDown(field, { key, isComposing: true });
  fireEvent.keyDown(field, { key, keyCode: 229 });
};

/** A window, by its width; a phone's has no mouse. */
const WIDTHS = { phone: 390, desktop: 900, wide: 1400 };
export type Size = keyof typeof WIDTHS;

export interface Page extends World {
  user: UserEvent;
  /** Draws `el`, once what it asks for has come. */
  show: (el: ReactElement) => Promise<void>;
  /** Draws `el` in the place of what's shown: the same screen on something else. */
  turn: (el: ReactElement) => Promise<void>;
  /** Clicks what has this name: a button, link, option… */
  click: (name: string | RegExp, role?: string) => Promise<void>;
  /** Presses keys, as `userEvent.keyboard` names them. */
  press: (keys: string) => Promise<void>;
  /** Replaces a field's text. */
  fill: (field: HTMLElement, text: string) => Promise<void>;
  /** A daemon says something unasked. */
  push: (from: Daemon, msg: object) => Promise<void>;
  /** Drops a daemon's connection. */
  drop: (from: Daemon, code?: number) => Promise<void>;
  resize: (to: Size) => Promise<void>;
  hash: () => string;
  /** The page as a person reads it: its text, runs of space as one. */
  text: () => string;
}

const text = () => (document.body.textContent ?? "").replace(/\s+/g, " ").trim();

/** A page on a store connected to home and, with `box`, to a second machine. */
export async function openPage({ size = "wide", box = false, ready }: {
  size?: Size;
  box?: boolean;
  /** Sets what the daemons and `valk web` answer, before anything connects. */
  ready?: (w: Pick<World, "home" | "box" | "local" | "http">) => void;
} = {}): Promise<Page> {
  let width = WIDTHS[size];
  const watching = new Set<() => void>();
  const matches = (query: string) =>
    query.split(" and ").every((q) => {
      const min = /min-width: (\d+)px/.exec(q);
      if (min) return width >= Number(min[1]);
      if (q.includes("pointer: fine")) return width > WIDTHS.phone;
      // Nothing waits on an animation that a test would have to sit through.
      return q.includes("prefers-reduced-motion");
    });
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() {
      return matches(query);
    },
    addEventListener: (_: string, f: () => void) => void watching.add(f),
    removeEventListener: (_: string, f: () => void) => void watching.delete(f),
  }));
  vi.stubGlobal("innerWidth", width);
  location.hash = "";
  document.body.innerHTML = "";

  const world = await start({ alone: !box, page: true, ready });
  vi.setSystemTime(NOON);
  world.store.useApp.setState({ now: NOON });
  const pass = (ms = 0) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  // The library waits on real time after each event, which never comes here.
  configure({
    asyncWrapper: async (f) => {
      const got = await f();
      await pass();
      return got;
    },
    // What it looked for and what the page says, not the page's whole markup.
    getElementError: (why) => new Error(`${why?.split("\n")[0]}\nThe page says: ${text()}`),
  });
  const user = userEvent.setup({ delay: null });
  let shown: ReturnType<typeof render>;
  return {
    ...world,
    pass,
    user,
    show: async (el) => {
      shown = render(el);
      await pass();
    },
    turn: async (el) => {
      shown.rerender(el);
      await pass();
    },
    click: async (name, role = "button") => {
      await user.click(screen.getByRole(role, { name }));
      await pass();
    },
    press: async (keys) => {
      await user.keyboard(keys);
      await pass();
    },
    fill: async (field, text) => {
      await user.clear(field);
      if (text) await user.click(field), await user.paste(text);
      await pass();
    },
    push: async (from, msg) => {
      act(() => from.push(msg));
      await pass();
    },
    drop: async (from, code) => {
      act(() => from.drop(code));
      await pass();
    },
    resize: async (to) => {
      width = WIDTHS[to];
      vi.stubGlobal("innerWidth", width);
      act(() => [...watching].forEach((f) => f()));
      await pass();
    },
    hash: () => location.hash,
    text,
  };
}

/** Takes the page down and puts the real timers and globals back. */
export function closePage(): void {
  cleanup();
  stop();
}
