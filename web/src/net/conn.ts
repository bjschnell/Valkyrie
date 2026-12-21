// The connection to `valk web`: one WebSocket, requests matched to replies by id,
// pushes handed to a callback. Framework-free on purpose. Phones suspend sockets
// whenever the app is backgrounded, so this spends much of its life reconnecting:
// backoff with jitter, an immediate retry when the page becomes visible or the
// network returns, and a keepalive whose missing reply means a dead socket.
// (Shape borrowed from Alice's socket.ts.)

import { type Notice, type Reply, type Request, type ServerMsg } from "../proto";
import { closeStatus } from "../lib/fleet";
import { pageBuild } from "../lib/build";
import { mismatch, type Mismatch } from "../lib/protocol";

/** `updated`: the server now has a newer build of this app (after an upgrade).
 * `unreachable`: another host (ADR-0026 §3) the home server can't get to. */
export type Status =
  | "connecting"
  | "open"
  | "reconnecting"
  | "offline"
  | "unpaired"
  | "outdated"
  | "updated"
  | "unreachable";

type Hello = Extract<Reply, { t: "hello" }>;

const SUBPROTOCOL = "valk.v1";
const CLOSE_UNPAIRED = 4401;
const KEEPALIVE_MS = 25_000;
const REPLY_TIMEOUT_MS = 10_000;
const BACKOFF_MS = [500, 1_000, 2_000, 4_000, 8_000, 15_000];
const JITTER = 0.2;

type Pending = { resolve: (r: Reply) => void; reject: (e: Error) => void; timer: number };

export interface ConnOptions {
  token: string;
  onPush: (msg: ServerMsg) => void;
  /** `outdated` comes with both protocols. */
  onStatus: (status: Status, mismatch?: Mismatch) => void;
  /** Called on every (re)connect once the daemon answered: resubscribe here. */
  /** `boot` names the daemon: a restarted one numbers its sessions afresh. */
  onReady: (boot: number) => void;
  /** Every `hello` the daemon answers, outdated or not: its version, its protocol. */
  onHello?: (hello: Hello) => void;
  /**
   * Another host, through the home server (ADR-0026 §3): its `/hosts/{name}/ws`
   * and token. Its `valk web` isn't the one that served this page, so its
   * build never reloads the page, and its daemon is held to `appProtocol`, the
   * protocol this app speaks (null until the home server said).
   */
  far?: { name: string; token: string; appProtocol: () => number | null };
}

const RELOADED_KEY = "valk.reloaded";

/**
 * Whether this tab hasn't yet reloaded for `build`, noting that it now will. One
 * try each: should the page and the server ever disagree on a build's name, the
 * page carries on as it is instead of reloading forever.
 */
function firstTry(build: string): boolean {
  try {
    if (sessionStorage.getItem(RELOADED_KEY) === build) return false;
    sessionStorage.setItem(RELOADED_KEY, build);
    return true;
  } catch {
    return false;
  }
}

export class Conn {
  private ws: WebSocket | null = null;
  private next = 1;
  private pending = new Map<number, Pending>();
  private attempt = 0;
  private timer: number | null = null;
  private keepalive: number | null = null;
  private stopped = false;
  status: Status = "connecting";

  constructor(private opts: ConnOptions) {}

  start(): void {
    window.addEventListener("online", this.retryNow);
    window.addEventListener("offline", this.wentOffline);
    document.addEventListener("visibilitychange", this.onVisible);
    this.connect();
  }

  stop(): void {
    this.stopped = true;
    window.removeEventListener("online", this.retryNow);
    window.removeEventListener("offline", this.wentOffline);
    document.removeEventListener("visibilitychange", this.onVisible);
    this.clearTimers();
    this.ws?.close(1000);
  }

  /** `timeoutMs` for a request the daemon takes long over (a move's summary). */
  request(msg: Request, timeoutMs = REPLY_TIMEOUT_MS): Promise<Reply> {
    return new Promise((resolve, reject) => {
      const ws = this.ws;
      if (!ws || ws.readyState !== WebSocket.OPEN) {
        reject(new Error("not connected"));
        return;
      }
      const req = this.next++;
      const timer = window.setTimeout(() => {
        this.pending.delete(req);
        reject(new Error("no reply"));
      }, timeoutMs);
      this.pending.set(req, { resolve, reject, timer });
      ws.send(JSON.stringify({ ...msg, req }));
    });
  }

  /** Fire-and-forget (keystrokes). False when there is no connection to send on. */
  send(msg: Notice): boolean {
    const ws = this.ws;
    if (!ws || ws.readyState !== WebSocket.OPEN) return false;
    ws.send(JSON.stringify(msg));
    return true;
  }

  private setStatus(status: Status, mismatch?: Mismatch): void {
    if (this.status === status) return;
    this.status = status;
    this.opts.onStatus(status, mismatch);
  }

  private connect(): void {
    if (this.stopped) return;
    if (!navigator.onLine) {
      this.setStatus("offline");
      return;
    }
    this.setStatus(this.attempt === 0 ? "connecting" : "reconnecting");
    const far = this.opts.far;
    const path = far ? `/hosts/${encodeURIComponent(far.name)}/ws` : "/ws";
    const url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}${path}`;
    const protocols = [SUBPROTOCOL, `bearer.${this.opts.token}`];
    if (far) protocols.push(`host.${far.token}`);
    let ws: WebSocket;
    try {
      ws = new WebSocket(url, protocols);
    } catch {
      this.setStatus("unpaired");
      return;
    }
    this.ws = ws;
    ws.onopen = () => {
      if (ws !== this.ws) return;
      void this.handshake();
    };
    ws.onmessage = (ev) => {
      if (ws !== this.ws) return;
      let msg: ServerMsg;
      try {
        msg = JSON.parse(ev.data as string);
      } catch {
        return;
      }
      if (msg.t === "ok" || msg.t === "err") {
        const p = this.pending.get(msg.req);
        if (!p) return;
        this.pending.delete(msg.req);
        window.clearTimeout(p.timer);
        if (msg.t === "ok") p.resolve(msg.reply);
        else p.reject(new Error(msg.message));
        return;
      }
      this.opts.onPush(msg);
    };
    ws.onclose = (ev) => {
      if (ws !== this.ws) return;
      this.ws = null;
      this.failPending();
      this.clearTimers();
      if (ev.code === CLOSE_UNPAIRED) {
        this.stopped = true;
        this.setStatus("unpaired");
        return;
      }
      const said = this.opts.far ? closeStatus(ev.code) : null;
      if (said) {
        // Not listed or not the user's own machine: nothing a retry changes.
        if (!said.retry) this.stopped = true;
        this.setStatus(said.status);
        if (said.retry) this.scheduleRetry(said.status);
        return;
      }
      this.scheduleRetry();
    };
  }

  private async handshake(): Promise<void> {
    let ready: Hello;
    try {
      const hello = await this.request({ t: "hello" });
      const far = this.opts.far;
      if (hello.t === "hello") this.opts.onHello?.(hello);
      if (far && hello.t === "hello") {
        // Held to this app's protocol, not the far `valk web`'s.
        const app = far.appProtocol();
        const differ = app !== null && app !== hello.protocol ? { daemon: hello.protocol, app } : null;
        if (differ) {
          this.stopped = true;
          this.setStatus("outdated", differ);
          this.ws?.close(1000);
          return;
        }
      }
      // Before the protocol: a newer app is the cure for a newer daemon.
      const build = pageBuild();
      if (!far && hello.t === "hello" && hello.web && build && hello.web !== build && firstTry(hello.web)) {
        this.stopped = true;
        this.setStatus("updated");
        this.ws?.close(1000);
        return;
      }
      const differ = hello.t === "hello" && !far ? mismatch(hello) : null;
      if (hello.t !== "hello" || differ) {
        this.stopped = true;
        this.setStatus("outdated", differ ?? undefined);
        this.ws?.close(1000);
        return;
      }
      ready = hello;
    } catch {
      this.ws?.close(4000);
      return;
    }
    this.attempt = 0;
    this.setStatus("open");
    this.keepalive = window.setInterval(() => {
      // No reply in time means the socket died without telling us (a phone that
      // slept); closing it starts a reconnect.
      this.request({ t: "hello" })
        .then((h) => h.t === "hello" && this.opts.onHello?.(h))
        .catch(() => this.ws?.close(4000));
    }, KEEPALIVE_MS);
    this.opts.onReady(ready.boot);
  }

  /** `keep`: a status that says more than `reconnecting` while it waits. */
  private scheduleRetry(keep?: Status): void {
    if (this.stopped) return;
    const base = BACKOFF_MS[Math.min(this.attempt, BACKOFF_MS.length - 1)];
    const delay = base * (1 - JITTER + Math.random() * 2 * JITTER);
    this.attempt++;
    this.setStatus(!navigator.onLine ? "offline" : (keep ?? "reconnecting"));
    this.timer = window.setTimeout(() => this.connect(), delay);
  }

  /** Tries to connect now instead of waiting out the backoff. */
  retryNow = (): void => {
    if (this.stopped || (this.ws && this.ws.readyState <= WebSocket.OPEN)) return;
    this.clearTimers();
    this.attempt = 0;
    this.connect();
  };

  private wentOffline = (): void => this.setStatus("offline");

  private onVisible = (): void => {
    if (document.visibilityState !== "visible") return;
    // A resumed phone's socket may be dead; the keepalive would find out late.
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.request({ t: "hello" }).catch(() => this.ws?.close(4000));
    } else {
      this.retryNow();
    }
  };

  private failPending(): void {
    for (const p of this.pending.values()) {
      window.clearTimeout(p.timer);
      p.reject(new Error("disconnected"));
    }
    this.pending.clear();
  }

  private clearTimers(): void {
    if (this.timer !== null) window.clearTimeout(this.timer);
    if (this.keepalive !== null) window.clearInterval(this.keepalive);
    this.timer = null;
    this.keepalive = null;
  }
}
