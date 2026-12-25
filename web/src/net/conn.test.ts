// The connection's life: requests matched to replies, reconnects, dead sockets,
// and each reason it stops trying. Over a stubbed socket and a fake clock.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CLOSE } from "../lib/fleet";
import { Conn, type ConnOptions, type Status } from "./conn";

/** The protocol both sides speak here; the app learns its own from `hello`. */
const PROTOCOL = 60;

class Socket {
  static OPEN = 1;
  static all: Socket[] = [];
  static refuse = false;
  readyState = 0;
  sent: { t: string; req?: number }[] = [];
  closed: number | undefined;
  onopen?: () => void;
  onmessage?: (e: { data: string }) => void;
  onclose?: (e: { code: number }) => void;
  constructor(
    readonly url: string,
    readonly protocols: string[],
  ) {
    if (Socket.refuse) throw new SyntaxError("bad subprotocol");
    Socket.all.push(this);
  }
  send(text: string) {
    this.sent.push(JSON.parse(text));
  }
  close(code: number) {
    this.closed = code;
    this.drop(code);
  }
  /** The server (or the network) ends it. */
  drop(code: number) {
    this.readyState = 3;
    this.onclose?.({ code });
  }
  push(msg: object) {
    this.onmessage?.({ data: JSON.stringify(msg) });
  }
  /** Replies to the last request. */
  async reply(reply: object) {
    this.push({ t: "ok", req: this.sent.at(-1)!.req, reply });
    await vi.advanceTimersByTimeAsync(0);
  }
}

const hello = (over: object = {}) => ({ t: "hello", protocol: PROTOCOL, app_protocol: PROTOCOL, boot: 7, ...over });
const last = () => Socket.all.at(-1)!;

let on: Record<string, () => void>;
let doc: { visibilityState: string; build: string | null };
let nav: { onLine: boolean };
let session: Map<string, string>;
let said: Status[];
let ready: number[];
let pushed: object[];

/** A started connection, its socket not open yet. */
function start(over: Partial<ConnOptions> = {}): Conn {
  const conn = new Conn({
    token: "tok",
    onPush: (m) => pushed.push(m),
    onStatus: (s) => said.push(s),
    onReady: (boot) => ready.push(boot),
    ...over,
  });
  conn.start();
  return conn;
}

/** Opens the newest socket and answers its handshake. */
async function open(reply: object = hello()) {
  last().readyState = 1;
  last().onopen?.();
  await last().reply(reply);
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5); // no jitter
  Socket.all = [];
  Socket.refuse = false;
  on = {};
  doc = { visibilityState: "visible", build: null };
  nav = { onLine: true };
  session = new Map();
  said = [];
  ready = [];
  pushed = [];
  const events = {
    addEventListener: (name: string, f: () => void) => void (on[name] = f),
    removeEventListener: (name: string) => void delete on[name],
  };
  vi.stubGlobal("window", { ...events, setTimeout, clearTimeout, setInterval, clearInterval });
  vi.stubGlobal("document", {
    ...events,
    get visibilityState() {
      return doc.visibilityState;
    },
    querySelectorAll: () => (doc.build === null ? [] : [{ href: `/assets/${doc.build}.js` }]),
  });
  vi.stubGlobal("navigator", nav);
  vi.stubGlobal("location", { protocol: "http:", host: "home:8790" });
  vi.stubGlobal("sessionStorage", {
    getItem: (k: string) => session.get(k) ?? null,
    setItem: (k: string, v: string) => void session.set(k, v),
  });
  vi.stubGlobal("HTMLScriptElement", class {});
  vi.stubGlobal("WebSocket", Socket);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("connecting", () => {
  it("is open once the daemon answered hello, not when the socket opens", async () => {
    const hellos: object[] = [];
    const conn = start({ onHello: (h) => hellos.push(h) });
    expect(last().url).toBe("ws://home:8790/ws");
    expect(last().protocols).toEqual(["valk.v1", "bearer.tok"]);
    last().readyState = 1;
    last().onopen?.();
    expect(conn.status).toBe("connecting");
    expect(ready).toEqual([]);
    await last().reply(hello());
    expect(conn.status).toBe("open");
    expect(ready).toEqual([7]);
    expect(hellos).toHaveLength(1);
  });

  it("uses wss on an https page, and reaches another host through home", () => {
    vi.stubGlobal("location", { protocol: "https:", host: "home" });
    start({ far: { name: "a b", token: "far", appProtocol: () => null } });
    expect(last().url).toBe("wss://home/hosts/a%20b/ws");
    expect(last().protocols).toEqual(["valk.v1", "bearer.tok", "host.far"]);
  });

  it("is unpaired when the token can't even be offered", () => {
    Socket.refuse = true;
    expect(start().status).toBe("unpaired");
  });

  it("waits for the network while offline, then connects at once", () => {
    nav.onLine = false;
    expect(start().status).toBe("offline");
    expect(Socket.all).toHaveLength(0);
    nav.onLine = true;
    on.online();
    expect(Socket.all).toHaveLength(1);
  });
});

describe("requests", () => {
  it("match replies by id, whatever order they arrive in", async () => {
    const conn = start();
    await open();
    const a = conn.request({ t: "list" });
    const b = conn.request({ t: "hosts" });
    const [ra, rb] = last().sent.slice(-2).map((m) => m.req);
    expect(ra).not.toBe(rb);
    last().push({ t: "ok", req: rb, reply: { t: "hosts" } });
    last().push({ t: "ok", req: ra, reply: { t: "sessions" } });
    expect(await a).toEqual({ t: "sessions" });
    expect(await b).toEqual({ t: "hosts" });
  });

  it("fail with the daemon's words, and leave the connection open", async () => {
    const conn = start();
    await open();
    const r = conn.request({ t: "list" });
    last().push({ t: "err", req: last().sent.at(-1)!.req, message: "no such session" });
    await expect(r).rejects.toThrow("no such session");
    expect(conn.status).toBe("open");
  });

  it("fail when no reply comes, by the caller's own limit, and ignore a late one", async () => {
    const conn = start();
    await open();
    const quick = expect(conn.request({ t: "list" })).rejects.toThrow("no reply");
    const req = last().sent.at(-1)!.req;
    const slow = conn.request({ t: "hosts" }, 60_000);
    let slowDone = false;
    void slow.then(() => (slowDone = true), () => (slowDone = true));
    await vi.advanceTimersByTimeAsync(10_000);
    await quick;
    expect(slowDone).toBe(false);
    last().push({ t: "ok", req, reply: { t: "sessions" } });
    expect(pushed).toEqual([]);
  });

  it("fail at once with no connection, or when it drops under them", async () => {
    const conn = start();
    await expect(conn.request({ t: "list" })).rejects.toThrow("not connected");
    expect(conn.send({ t: "input", id: 1, bytes: [] } as never)).toBe(false);
    await open();
    expect(conn.send({ t: "input", id: 1, bytes: [] } as never)).toBe(true);
    const r = expect(conn.request({ t: "list" })).rejects.toThrow("disconnected");
    last().drop(1006);
    await r;
  });

  it("hand everything else to onPush, and skip what isn't JSON", async () => {
    start();
    await open();
    last().onmessage?.({ data: "{oops" });
    last().push({ t: "queue", items: [] });
    expect(pushed).toEqual([{ t: "queue", items: [] }]);
  });
});

describe("reconnecting", () => {
  it("backs off longer each time, up to 15 seconds, and starts over once open", async () => {
    const conn = start();
    for (const wait of [500, 1_000, 2_000, 4_000, 8_000, 15_000, 15_000]) {
      const n = Socket.all.length;
      last().drop(1006);
      expect(conn.status).toBe("reconnecting");
      await vi.advanceTimersByTimeAsync(wait - 1);
      expect(Socket.all).toHaveLength(n);
      await vi.advanceTimersByTimeAsync(1);
      expect(Socket.all).toHaveLength(n + 1);
    }
    await open();
    last().drop(1006);
    const n = Socket.all.length;
    await vi.advanceTimersByTimeAsync(500);
    expect(Socket.all).toHaveLength(n + 1);
  });

  it("keeps within 20% of the backoff either way", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0);
    start();
    last().drop(1006);
    await vi.advanceTimersByTimeAsync(399);
    expect(Socket.all).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(Socket.all).toHaveLength(2);
  });

  it("drops a socket that stops answering the keepalive", async () => {
    const conn = start();
    await open();
    await vi.advanceTimersByTimeAsync(25_000);
    expect(last().sent.at(-1)!.t).toBe("hello");
    await last().reply(hello());
    expect(conn.status).toBe("open");
    await vi.advanceTimersByTimeAsync(25_000 + 10_000);
    expect(Socket.all[0].closed).toBe(4000);
    expect(conn.status).toBe("reconnecting");
  });

  it("tries again when the handshake gets no answer", async () => {
    const conn = start();
    last().readyState = 1;
    last().onopen?.();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(last().closed).toBe(4000);
    expect(conn.status).toBe("reconnecting");
    expect(ready).toEqual([]);
  });

  it("checks an open socket when the page shows again, and skips the backoff on a dead one", async () => {
    start();
    await open();
    const before = last().sent.length;
    doc.visibilityState = "hidden";
    on.visibilitychange();
    expect(last().sent).toHaveLength(before);
    doc.visibilityState = "visible";
    on.visibilitychange();
    expect(last().sent).toHaveLength(before + 1);
    await vi.advanceTimersByTimeAsync(10_000); // no reply: dead
    expect(last().closed).toBe(4000);
    on.visibilitychange();
    expect(Socket.all).toHaveLength(2);
  });

  it("leaves a live or opening socket alone when asked to retry now", async () => {
    const conn = start();
    conn.retryNow();
    await open();
    conn.retryNow();
    expect(Socket.all).toHaveLength(1);
  });

  it("says offline, not reconnecting, when the network went", async () => {
    const conn = start();
    await open();
    nav.onLine = false;
    on.offline();
    expect(conn.status).toBe("offline");
    last().drop(1006);
    expect(conn.status).toBe("offline");
  });

  it("ignores a socket it has replaced", async () => {
    const conn = start();
    const old = last();
    old.drop(1006);
    await vi.advanceTimersByTimeAsync(500);
    await open();
    old.onopen?.();
    old.push({ t: "queue", items: [] });
    old.drop(4401);
    expect(old.sent).toEqual([]);
    expect(pushed).toEqual([]);
    expect(conn.status).toBe("open");
  });
});

describe("stopping", () => {
  /** Nothing brings it back: not time, not the network, not the page. */
  async function staysStopped() {
    const n = Socket.all.length;
    on.online?.();
    on.visibilitychange?.();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(Socket.all).toHaveLength(n);
  }

  it("for good when told to, taking its listeners with it", async () => {
    const conn = start();
    await open();
    conn.stop();
    expect(last().closed).toBe(1000);
    expect(on).toEqual({});
    await staysStopped();
  });

  it("when the token is refused", async () => {
    const conn = start();
    last().drop(4401);
    expect(conn.status).toBe("unpaired");
    await staysStopped();
  });

  it("when the daemon speaks another protocol, with both named", async () => {
    let differ: unknown;
    const conn = start({ onStatus: (_, m) => (differ = m) });
    await open(hello({ protocol: PROTOCOL + 1 }));
    expect(conn.status).toBe("outdated");
    expect(differ).toEqual({ daemon: PROTOCOL + 1, app: PROTOCOL });
    expect(ready).toEqual([]);
    await staysStopped();
  });

  it("to load the server's newer app, once per build", async () => {
    doc.build = "old";
    start();
    await open(hello({ web: "/assets/new.js" }));
    expect(said.at(-1)).toBe("updated");
    await staysStopped();
    // The reloaded page still says "old": it carries on instead of looping.
    const again = start();
    await open(hello({ web: "/assets/new.js" }));
    expect(again.status).toBe("open");
  });

  it("without reloading where the tab can't remember it did", async () => {
    doc.build = "old";
    vi.stubGlobal("sessionStorage", {
      getItem: () => {
        throw new Error("blocked");
      },
    });
    const conn = start();
    await open(hello({ web: "/assets/new.js" }));
    expect(conn.status).toBe("open");
  });
});

describe("another host", () => {
  const far = (app: number | null = PROTOCOL) => ({ far: { name: "box", token: "far", appProtocol: () => app } });

  it("is held to this app's protocol, and never reloads the page", async () => {
    doc.build = "old";
    const ok = start(far());
    await open(hello({ web: "/assets/new.js", app_protocol: PROTOCOL + 5 }));
    expect(ok.status).toBe("open");
    const old = start(far());
    await open(hello({ protocol: PROTOCOL - 1 }));
    expect(old.status).toBe("outdated");
  });

  it("isn't judged before home said what this app speaks", async () => {
    const conn = start(far(null));
    await open(hello({ protocol: PROTOCOL - 1 }));
    expect(conn.status).toBe("open");
  });

  it("keeps trying one that's down, and says so while it waits", async () => {
    const conn = start(far());
    last().drop(CLOSE.unreachable);
    expect(conn.status).toBe("unreachable");
    await vi.advanceTimersByTimeAsync(500);
    expect(Socket.all).toHaveLength(2);
  });

  it.each([
    [CLOSE.notListed, "unreachable"],
    [CLOSE.notYours, "unreachable"],
    [CLOSE.farUnpaired, "unpaired"],
  ])("stops at close code %i, which a retry can't change", async (code, status) => {
    const conn = start(far());
    last().drop(code);
    expect(conn.status).toBe(status);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(Socket.all).toHaveLength(1);
  });
});
