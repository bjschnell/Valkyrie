// Chats on another host (#530): what the store sends, and to which daemon,
// over stubbed sockets.
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { PROTOCOL } from "./proto";

type Sent = { t: string; req?: number; [k: string]: unknown };

class Socket {
  static OPEN = 1;
  static all: Record<string, Socket> = {};
  readyState = 1;
  sent: Sent[] = [];
  onopen?: () => void;
  onmessage?: (e: { data: string }) => void;
  onclose?: (e: { code: number }) => void;
  readonly host: string;
  constructor(url: string) {
    this.host = /\/hosts\/(.+)\/ws$/.exec(url)?.[1] ?? "home";
    Socket.all[this.host] = this;
    setTimeout(() => this.onopen?.());
  }
  close() {}
  push(msg: object) {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }
  send(text: string) {
    const msg = JSON.parse(text) as Sent;
    this.sent.push(msg);
    if (msg.req === undefined) return;
    const reply = this.answer(msg);
    setTimeout(() => this.push(reply ? { t: "ok", req: msg.req, reply } : { t: "err", req: msg.req, message: "no" }));
  }
  answer(msg: Sent): object | null {
    switch (msg.t) {
      case "hello":
        return { t: "hello", protocol: PROTOCOL, app_protocol: PROTOCOL, boot: 1 };
      case "hosts":
        return { t: "hosts", hosts: ["box:7900"], chat_host: "box" };
      case "chat_host":
        return { t: "hosts", hosts: ["box:7900"], chat_host: msg.set || undefined };
      case "list":
        return { t: "sessions", sessions: [] };
      case "start_chat":
      case "resume":
        return { t: "session", info: { id: 12 } };
      case "history":
        return { t: "history", sessions: [{ key: `${this.host}-1` }] };
      default:
        return null;
    }
  }
}

const kept = (seed: Record<string, string>) => {
  const m = new Map(Object.entries(seed));
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v), removeItem: (k: string) => void m.delete(k) };
};

const to = (host: string, t: string) => Socket.all[host].sent.filter((m) => m.t === t);

describe("chats on the chat host", () => {
  let store: typeof import("./store");
  beforeAll(async () => {
    const events = { addEventListener() {}, removeEventListener() {} };
    vi.stubGlobal("window", { ...events, setTimeout, clearTimeout, setInterval, clearInterval, matchMedia: () => ({ matches: false, ...events }) });
    vi.stubGlobal("document", { ...events, visibilityState: "visible", hidden: false, documentElement: { dataset: {}, style: {}, classList: { toggle() {} } }, querySelector: () => null, querySelectorAll: () => [] });
    vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: () => "" }));
    vi.stubGlobal("navigator", { onLine: true });
    vi.stubGlobal("location", { protocol: "http:", host: "home", hash: "" });
    vi.stubGlobal("localStorage", kept({ "valk.token": "t", "valk.host.box": "far" }));
    vi.stubGlobal("sessionStorage", kept({}));
    vi.stubGlobal("fetch", async () => ({ ok: false }));
    vi.stubGlobal("WebSocket", Socket);
    store = await import("./store");
    store.useApp.setState({ token: "t" });
    store.connect();
    await vi.waitFor(() => expect(store.useApp.getState().hosts.box?.status).toBe("open"));
  });
  afterAll(() => vi.unstubAllGlobals());

  it("takes the chat host with the hosts list, and starts and resumes there", async () => {
    expect(store.useApp.getState().chatHost).toBe("box");
    expect(await store.startChat("hi", null, "box")).toBe(12);
    expect(await store.resume("17-3", "and?", "box")).toBe(12);
    expect(to("box", "start_chat")).toHaveLength(1);
    expect(to("box", "resume")[0]).toMatchObject({ key: "17-3", text: "and?" });
    expect(to("home", "start_chat")).toHaveLength(0);
    expect(to("home", "resume")).toHaveLength(0);
  });

  it("reads every connected host's past chats", async () => {
    expect(await store.farPastSessions()).toEqual({ box: [{ key: "box-1" }] });
    expect(await store.pastSessions()).toEqual([{ key: "home-1" }]);
  });

  it("reads an ended chat from its own host only", () => {
    store.openPast("17-3", "box");
    expect(to("box", "chat").at(-1)).toMatchObject({ past: "17-3" });
    const page = { t: "chat", session: 0, past: "17-3", reset: true, items: [], missing: true };
    Socket.all.home.push(page);
    expect(store.useApp.getState().pastChat?.chat).toBeNull();
    Socket.all.box.push(page);
    expect(store.useApp.getState().pastChat?.chat).not.toBeNull();
    store.closePast();
    expect(to("box", "chat").at(-1)).toMatchObject({ session: null });
  });

  it("asks home to change the chat host, and never falls back when it's down", async () => {
    await store.setChatHost("");
    expect(to("home", "chat_host")).toHaveLength(1);
    expect(store.useApp.getState().chatHost).toBe("");
    await expect(store.startChat("hi", null, "nas")).rejects.toThrow("nas isn't connected");
    expect(to("home", "start_chat")).toHaveLength(0);
  });
});
