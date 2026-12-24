// New session beside the list (#576): the composer offers a plain shell, as the
// launcher a phone gets does.
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { PROTOCOL } from "../proto";

type Sent = { t: string; req?: number; [k: string]: unknown };
const sent: Sent[] = [];

class Socket {
  static OPEN = 1;
  readyState = 1;
  onopen?: () => void;
  onmessage?: (e: { data: string }) => void;
  constructor() {
    setTimeout(() => this.onopen?.());
  }
  close() {}
  send(text: string) {
    const msg = JSON.parse(text) as Sent;
    sent.push(msg);
    if (msg.req === undefined) return;
    const reply =
      msg.t === "hello"
        ? { t: "hello", protocol: PROTOCOL, app_protocol: PROTOCOL, boot: 1 }
        : msg.t === "list"
          ? { t: "sessions", sessions: [] }
          : msg.t === "spawn"
            ? { t: "session", info: { id: 12 } }
            : null;
    const answer = reply ? { t: "ok", req: msg.req, reply } : { t: "err", req: msg.req, message: "no" };
    setTimeout(() => this.onmessage?.({ data: JSON.stringify(answer) }));
  }
}

const buttons = (el: ReactElement) =>
  [...renderToStaticMarkup(el).matchAll(/<button[^>]*>(.*?)<\/button>/g)].map((m) => m[1].replace(/<[^>]+>/g, "").trim());

describe("New session on a wide window", () => {
  let store: typeof import("../store");
  let composer: typeof import("./Composer");
  // Left stubbed: the file has its worker to itself, and late replies still use them.
  beforeAll(async () => {
    const events = { addEventListener() {}, removeEventListener() {} };
    const kept: Record<string, string> = { "valk.token": "t" };
    vi.stubGlobal("window", { ...events, setTimeout, clearTimeout, setInterval, clearInterval, matchMedia: () => ({ matches: false, ...events }) });
    vi.stubGlobal("document", { ...events, visibilityState: "visible", hidden: false, documentElement: { dataset: {}, style: {}, classList: { toggle() {} } }, querySelector: () => null, querySelectorAll: () => [] });
    vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: () => "" }));
    vi.stubGlobal("navigator", { onLine: true, platform: "Linux", userAgent: "" });
    vi.stubGlobal("location", { protocol: "http:", host: "home", hash: "" });
    vi.stubGlobal("localStorage", { getItem: (k: string) => kept[k] ?? null, setItem() {}, removeItem() {} });
    vi.stubGlobal("sessionStorage", { getItem: () => null, setItem() {}, removeItem() {} });
    vi.stubGlobal("fetch", async () => ({ ok: true, json: async () => ({ home: "/home/u", shell: "/usr/bin/fish", recent: [] }) }));
    vi.stubGlobal("WebSocket", Socket);
    store = await import("../store");
    composer = await import("./Composer");
    store.useApp.setState({ token: "t" });
    store.connect();
    await vi.waitFor(() => expect(store.useApp.getState().status).toBe("open"));
  });

  it("offers a plain shell", () => {
    expect(buttons(createElement(composer.HomePane))).toContain("Shell");
  });

  it("offers none where the line starts a chat", () => {
    expect(buttons(createElement(composer.Composer, { chat: true }))).not.toContain("Shell");
  });

  it("starts your shell in the repository itself, or your home folder with none", async () => {
    expect(await store.startShell("/r/api")).toBe(12);
    expect(await store.startShell(null)).toBe(12);
    expect(sent.filter((m) => m.t === "spawn").map((m) => m.spec)).toMatchObject([
      { command: ["/usr/bin/fish"], cwd: "/r/api", name: null, worktree: null },
      { command: ["/usr/bin/fish"], cwd: "/home/u", name: null, worktree: null },
    ]);
  });
});
