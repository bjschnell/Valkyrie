// @vitest-environment happy-dom
// Turning notifications on and off, and keeping the server's record of them, with
// the browser's push service faked.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { disablePush, enablePush, pushState, registerWorker } from "./push";

// "key!" and "old!", as the server and the browser give them.
const KEY = "a2V5IQ";
const bytes = (s: string) => new TextEncoder().encode(s).buffer;
const sub = (key: string) => ({ endpoint: "https://push.example/1", options: { applicationServerKey: bytes(key) }, toJSON: () => ({ endpoint: "https://push.example/1", key }), unsubscribe: vi.fn(async () => void (now = null)) });
let now: ReturnType<typeof sub> | null;
let permission: string;
let down: boolean;
let asked: [string, unknown][];
const register = vi.fn(async () => {});

beforeEach(() => {
  now = null;
  permission = "granted";
  down = false;
  asked = [];
  register.mockClear();
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("PushManager", {});
  vi.stubGlobal("Notification", { get permission() { return permission; }, requestPermission: async () => permission });
  const pushManager = { getSubscription: async () => now, subscribe: async () => (now = sub("key!")) };
  Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { ready: Promise.resolve({ pushManager }), register } });
  vi.stubGlobal("fetch", async (path: string, init?: RequestInit) => {
    if (down) throw new Error("offline");
    asked.push([String(path), init?.body ? JSON.parse(String(init.body)) : null]);
    return new Response(JSON.stringify({ key: KEY }));
  });
});
afterEach(() => {
  vi.unstubAllGlobals();
  delete (navigator as { serviceWorker?: unknown }).serviceWorker;
});

it("is off until allowed and subscribed", async () => {
  permission = "default";
  expect(await pushState("t")).toBe("off");
  permission = "denied";
  expect(await pushState("t")).toBe("denied");
  expect(await enablePush("t")).toBe(false);
  permission = "granted";
  expect(await pushState("t")).toBe("off");
  expect(asked).toEqual([]);
});

it("subscribes with the server's key, and tells the server", async () => {
  expect(await enablePush("t")).toBe(true);
  expect(asked).toEqual([["/api/push", null], ["/api/push/subscribe", { endpoint: "https://push.example/1", key: "key!" }]]);
  // Sent again each time, so a server that lost it has it.
  asked = [];
  expect(await pushState("t")).toBe("on");
  expect(asked.map(([p]) => p)).toEqual(["/api/push", "/api/push/subscribe"]);
});

it("replaces one made for a server's older key", async () => {
  const old = (now = sub("old!"));
  expect(await pushState("t")).toBe("on");
  expect(old.unsubscribe).toHaveBeenCalled();
  expect(asked.at(-1)).toEqual(["/api/push/subscribe", { endpoint: "https://push.example/1", key: "key!" }]);
});

it("is still on when the server can't be reached", async () => {
  now = sub("key!");
  down = true;
  expect(await pushState("t")).toBe("on");
});

it("turns off here even when the server can't hear it", async () => {
  const on = (now = sub("key!"));
  await disablePush("t");
  expect(asked).toEqual([["/api/push/unsubscribe", { endpoint: "https://push.example/1" }]]);
  now = on;
  down = true;
  await disablePush("t");
  expect(on.unsubscribe).toHaveBeenCalledTimes(2);
  now = null;
  await disablePush("t");
});

it("registers the worker where one can run", () => {
  registerWorker();
  expect(register).toHaveBeenCalledWith("/sw.js");
  vi.stubGlobal("isSecureContext", false);
  registerWorker();
  expect(register).toHaveBeenCalledTimes(1);
});
