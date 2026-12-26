// The store for its tests: a fresh one each time, over a browser that isn't
// there and a socket to each of two daemons, home's and box's. Both number
// their sessions and items from 1, as real ones do, so whatever reaches the
// wrong host shows.
import { vi } from "vitest";

export type Sent = { t: string; req?: number; [k: string]: unknown };
type Answer = object | Error | ((msg: Sent) => object | Error);

/** One daemon behind the socket the store opened to it. */
export class Daemon {
  /** Every message it got, oldest first; without the handshake's (`start` drops it). */
  sent: Sent[] = [];
  /** What it answers, by request; an `Error` refuses. Anything else is `done`. */
  answers: Record<string, Answer> = {};
  /** While set, replies wait for `release`. */
  holding = false;
  socket: Socket | null = null;
  private held: (() => void)[] = [];

  constructor(readonly name: string) {}

  /** The messages of one kind it got. */
  got(t: string): Sent[] {
    return this.sent.filter((m) => m.t === t).map(({ req: _, ...m }) => m as Sent);
  }

  /** What was typed into `session`, as text, one entry per message. */
  typed(session: number): string[] {
    return this.got("input")
      .filter((m) => m.session === session)
      .map((m) => String.fromCharCode(...(m.data as number[])));
  }

  push(msg: object): void {
    this.socket?.onmessage?.({ data: JSON.stringify(msg) });
  }

  /** Drops the connection, as `code`. */
  drop(code = 1006): void {
    const s = this.socket;
    if (s) s.readyState = 3;
    s?.onclose?.({ code });
  }

  receive(msg: Sent): void {
    this.sent.push(msg);
    if (msg.req === undefined) return;
    const socket = this.socket;
    const reply = () => {
      const set = this.answers[msg.t] ?? { t: "done" };
      const said = typeof set === "function" ? set(msg) : set;
      const wire = said instanceof Error ? { t: "err", req: msg.req, message: said.message } : { t: "ok", req: msg.req, reply: said };
      socket?.onmessage?.({ data: JSON.stringify(wire) });
    };
    if (this.holding) this.held.push(reply);
    else queueMicrotask(reply);
  }

  /** Sends the replies held so far, in the order asked. */
  release(): void {
    this.holding = false;
    for (const reply of this.held.splice(0)) reply();
  }
}

class Socket {
  static OPEN = 1;
  readyState = 0;
  onopen?: () => void;
  onmessage?: (e: { data: string }) => void;
  onclose?: (e: { code: number }) => void;
  constructor(
    readonly daemon: Daemon,
    readonly protocols: string[],
  ) {
    daemon.socket = this;
    queueMicrotask(() => {
      this.readyState = 1;
      this.onopen?.();
    });
  }
  close(): void {
    this.readyState = 3;
  }
  send(text: string): void {
    this.daemon.receive(JSON.parse(text) as Sent);
  }
}

/** Listeners on `window` or `document`, and the events that reach them. */
class Events {
  private on = new Map<string, Set<(e: object) => void>>();
  addEventListener = (t: string, f: (e: object) => void) => void this.on.set(t, (this.on.get(t) ?? new Set()).add(f));
  removeEventListener = (t: string, f: (e: object) => void) => void this.on.get(t)?.delete(f);
  fire(t: string, e: object = {}): void {
    for (const f of [...(this.on.get(t) ?? [])]) f(e);
  }
}

const storage = (seed: Record<string, string>) => {
  const kept = new Map(Object.entries(seed));
  return {
    getItem: (k: string) => kept.get(k) ?? null,
    setItem: (k: string, v: string) => void kept.set(k, v),
    removeItem: (k: string) => void kept.delete(k),
  };
};

export const session = (id: number, name = `s${id}`, seq = 1) => ({ id, name, status: { state: "working", seq } });
export const item = (id: number, more: object = {}) => ({ id, number: id, title: `item ${id}`, status: "open", by: "human", ...more });
export const proposal = (id: number) => ({ id, project: "/app", title: `rule ${id}`, updated: 100 + id });
export const waiting = (id: number, seq = 1, state = "needs_input") => ({ session: id, name: `s${id}`, status: { state, seq } });

type Store = typeof import("./store");
type Reply = { status?: number; body?: unknown };

export interface World {
  store: Store;
  home: Daemon;
  box: Daemon;
  /** The other daemons connected to, by name. */
  daemon: (name: string) => Daemon;
  state: () => ReturnType<Store["useApp"]["getState"]>;
  toast: () => string | undefined;
  window: Events;
  document: Events & { visibilityState: string };
  location: { hash: string; reload: ReturnType<typeof vi.fn> };
  local: ReturnType<typeof storage>;
  clipboard: string[];
  /** `valk web`'s own HTTP answers, by path, and what was asked. */
  http: Record<string, Reply>;
  asked: { path: string; init?: RequestInit }[];
  /** Draws a frame. */
  paint: () => void;
  /** Lets replies in, and `ms` pass. */
  pass: (ms?: number) => Promise<void>;
}

/** A store connected to home and, unless `alone`, to box. `page`: the test has a
 * real DOM (`screen.testkit.tsx`), so only the network and storage are stood in
 * for, and `window`, `document` and `location` here are the page's own. `ready`
 * runs before the store connects. */
export async function start({ alone = false, page = false, ready }: { alone?: boolean; page?: boolean; ready?: (w: Pick<World, "home" | "box" | "local" | "http">) => void } = {}): Promise<World> {
  vi.resetModules();
  vi.useFakeTimers();
  const daemons = new Map<string, Daemon>();
  const daemon = (name: string): Daemon => {
    let d = daemons.get(name);
    if (!d) {
      d = new Daemon(name);
      d.answers = { hello: { t: "hello", protocol: 40, app_protocol: 40, boot: name === "home" ? 1 : 2, version: `v-${name}` }, list: { t: "sessions", sessions: [] } };
      daemons.set(name, d);
    }
    return d;
  };
  const home = daemon("home");
  const box = daemon("box");
  home.answers.hosts = (msg) => ({ t: "hosts", hosts: msg.set ?? (alone ? [] : ["box:7900"]) });

  const local = storage({ "valk.token": "home-token", ...(alone ? {} : { "valk.host.box": "box-token" }) });
  const asked: World["asked"] = [];
  const http: World["http"] = {};
  const clipboard: string[] = [];
  let frames: (() => void)[] = [];
  const win = new Events();
  const doc = Object.assign(new Events(), {
    visibilityState: "visible",
    activeElement: null,
    documentElement: { dataset: {}, style: {}, classList: { toggle() {} } },
    querySelector: () => null,
    querySelectorAll: () => [],
  });
  const location = { protocol: "http:", host: "home", hash: "", reload: vi.fn() };
  if (!page) vi.stubGlobal(
    "window",
    Object.assign(win, {
      setTimeout: (f: () => void, ms: number) => setTimeout(f, ms),
      clearTimeout: (t: number) => clearTimeout(t),
      setInterval: (f: () => void, ms: number) => setInterval(f, ms),
      clearInterval: (t: number) => clearInterval(t),
      matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    }),
  );
  if (!page) {
    vi.stubGlobal("document", doc);
    vi.stubGlobal("location", location);
    vi.stubGlobal("HTMLInputElement", class {});
    vi.stubGlobal("HTMLTextAreaElement", class {});
    vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: () => "#102030" }));
    vi.stubGlobal("navigator", { onLine: true, userAgent: "", clipboard: { writeText: async (t: string) => void clipboard.push(t) } });
    vi.stubGlobal("requestAnimationFrame", (f: () => void) => frames.push(f));
    vi.stubGlobal("cancelAnimationFrame", () => void (frames = []));
  }
  vi.stubGlobal("localStorage", local);
  vi.stubGlobal("sessionStorage", storage({}));
  vi.stubGlobal("fetch", async (path: string, init?: RequestInit) => {
    asked.push({ path, init });
    const { status = 200, body = {} } = http[path] ?? { status: 404 };
    return { ok: status < 300, status, json: async () => body, text: async () => (typeof body === "string" ? body : "") };
  });
  vi.stubGlobal(
    "WebSocket",
    class extends Socket {
      constructor(url: string, protocols: string[]) {
        super(daemon(/\/hosts\/(.+)\/ws$/.exec(url)?.[1] ?? "home"), protocols);
      }
    },
  );

  ready?.({ home, box, local, http });
  const store = await import("./store");
  const pass = async (ms = 0) => void (await vi.advanceTimersByTimeAsync(ms));
  store.connect();
  await pass(1);
  home.sent = [];
  box.sent = [];
  return {
    store, home, box, daemon, local, asked, http, clipboard, location, pass,
    window: win,
    document: doc,
    state: store.useApp.getState,
    toast: () => store.useApp.getState().toast?.text,
    paint: () => frames.splice(0).forEach((f) => f()),
  };
}

/** Puts the real browser globals and timers back. */
export function stop(): void {
  vi.useRealTimers();
  vi.unstubAllGlobals();
}
