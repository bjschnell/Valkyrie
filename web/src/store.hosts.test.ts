// The connections: home's, one per paired host, and what each needs again when
// it comes back. Then this browser's own pieces: files, notifications, install.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ALL } from "./lib/fleet";
import { item, session, start, stop, waiting, type World } from "./store.testkit";

let w: World;
beforeEach(async () => void (w = await start()));
afterEach(stop);

const hosts = () => Object.keys(w.state().hosts);
const auth = (path: string) => w.asked.find((a) => a.path === path)?.init;

describe("home's connection", () => {
  it("says who it's talking to", () => {
    expect(w.state()).toMatchObject({ status: "open", boot: 1, version: "v-home", appProtocol: 40, chatHostKnown: true, hostList: ["box:7900"] });
  });

  it("tells the daemon whether the app is on screen", () => {
    w.document.visibilityState = "hidden";
    w.document.fire("visibilitychange");
    w.document.visibilityState = "visible";
    w.document.fire("visibilitychange");
    expect(w.home.got("visible").map((m) => m.visible)).toEqual([false, true]);
  });

  it("lists sessions every two seconds, while it's looked at", async () => {
    w.home.answers.list = { t: "sessions", sessions: [session(1)] };
    await w.pass(2_000);
    expect(w.state().sessions).toHaveLength(1);
    w.home.sent = [];
    w.document.visibilityState = "hidden";
    await w.pass(10_000);
    expect(w.home.got("list")).toEqual([]);
  });

  it("is tried again at once when asked, and only one is kept", async () => {
    w.home.drop();
    expect(w.state().status).toBe("reconnecting");
    w.store.reconnect();
    await w.pass();
    expect(w.state().status).toBe("open");
    w.home.sent = [];
    w.store.connect();
    await w.pass();
    expect(w.home.got("hello")).toEqual([]);
  });

  it("ends, with every other, when the token is forgotten", async () => {
    w.store.forgetToken();
    expect(w.state()).toMatchObject({ token: null, status: "unpaired" });
    expect(w.local.getItem("valk.token")).toBeNull();
    expect([w.home.socket!.readyState, w.box.socket!.readyState]).toEqual([3, 3]);
    w.store.connect();
    w.home.sent = [];
    await w.pass(20_000);
    expect(w.home.sent).toEqual([]);
    w.store.saveToken("new");
    expect(w.state()).toMatchObject({ token: "new", status: "connecting" });
    w.store.connect();
    await w.pass(1);
    expect(w.home.socket!.protocols).toEqual(["valk.v1", "bearer.new"]);
    expect(w.state().hosts.box.status).toBe("open");
  });

  it("shows an outdated app what differs", async () => {
    w.home.answers.hello = { t: "hello", protocol: 41, app_protocol: 40, boot: 1 };
    w.home.drop();
    await w.pass(1_000);
    expect(w.state()).toMatchObject({ status: "outdated", mismatch: { daemon: 41, app: 40 } });
  });
});

describe("a newer app on the server", () => {
  const upgraded = async () => {
    vi.stubGlobal("HTMLScriptElement", class {});
    Object.assign(w.document, { querySelectorAll: () => [{ href: "http://home/assets/old.js" }] });
    w.home.answers.hello = { t: "hello", protocol: 40, app_protocol: 40, boot: 1, web: "/assets/new.js" };
    w.home.drop();
    await w.pass(1_000);
    expect(w.state().status).toBe("updated");
  };

  it("is loaded at once", async () => {
    await upgraded();
    expect(w.location.reload).toHaveBeenCalledTimes(1);
  });

  it("waits till you've stopped typing", async () => {
    const field = new (globalThis.HTMLTextAreaElement as unknown as new () => object)();
    Object.assign(w.document, { activeElement: field });
    await upgraded();
    expect(w.location.reload).not.toHaveBeenCalled();
    Object.assign(w.document, { activeElement: null });
    w.document.fire("focusout");
    await w.pass();
    expect(w.location.reload).toHaveBeenCalledTimes(1);
  });
});

describe("another host", () => {
  it("connects through home with its own token", () => {
    expect(w.box.socket!.protocols).toEqual(["valk.v1", "bearer.home-token", "host.box-token"]);
    expect(w.state().hosts.box).toMatchObject({ entry: "box:7900", paired: true, status: "open", boot: 2, version: "v-box" });
    expect(JSON.parse(w.local.getItem("valk.hosts.seen")!)).toEqual({ box: w.state().hosts.box.seen });
  });

  it("leaves every list the moment it drops, and comes back", async () => {
    w.box.answers.list = { t: "sessions", sessions: [session(1)] };
    w.box.push({ t: "queue", items: [waiting(1, 1, "idle")], moves: [{}] });
    w.box.push({ t: "items", items: [item(1)], launches: [{}] });
    w.box.push({ t: "jobs", jobs: [{}] });
    await w.pass();
    expect(w.state().hosts.box.sessions).toHaveLength(1);
    w.box.drop();
    expect(w.state().hosts.box).toMatchObject({ status: "reconnecting", sessions: [], queue: [], moves: [], items: [], launches: [], jobs: null });
    expect(w.state().status).toBe("open");
    await w.pass(1_000);
    expect(w.state().hosts.box).toMatchObject({ status: "open", items: [] });
    // Its old lists don't come back with home's next push.
    w.home.push({ t: "items", items: [item(2)] });
    expect(w.state().hosts.box.items).toEqual([]);
  });

  it("is held to this app's protocol, and tried again only when asked", async () => {
    const hello = w.box.answers.hello;
    w.box.answers.hello = { t: "hello", protocol: 39, app_protocol: 39, boot: 2 };
    w.box.drop();
    await w.pass(60_000);
    expect(w.state().hosts.box).toMatchObject({ status: "outdated", mismatch: { daemon: 39, app: 40 } });
    w.box.answers.hello = hello;
    await w.pass(60_000);
    expect(w.state().hosts.box.status).toBe("outdated");
    w.store.retryHost("box");
    await w.pass(1);
    expect(w.state().hosts.box.status).toBe("open");
  });

  it("that's only down is tried again now", async () => {
    w.box.drop();
    w.store.retryHost("box");
    await w.pass(1);
    expect(w.state().hosts.box.status).toBe("open");
  });

  it("can be picked while it's listed", async () => {
    w.store.pickHost("nas");
    w.store.pickJobsHost("nas");
    expect(w.state()).toMatchObject({ picked: "", jobsPicked: ALL });
    w.store.pickHost("box");
    w.store.pickJobsHost("box");
    expect(w.state()).toMatchObject({ picked: "box", jobsPicked: "box" });
    w.box.drop();
    expect(w.state().picked).toBe("box");
    await w.store.removeHost("box");
    expect(w.state()).toMatchObject({ picked: "", jobsPicked: ALL });
  });
});

describe("adding a host", () => {
  it("lists it at home, pairs through home, and connects", async () => {
    w.http["/hosts/nas/api/pair"] = { body: { token: "nas-token" } };
    await w.store.addHost(" NAS:7901 ", "123456", "phone");
    expect(w.home.got("hosts")).toEqual([{ t: "hosts", set: ["box:7900", "nas:7901"] }]);
    const asked = auth("/hosts/nas/api/pair")!;
    expect(asked.headers).toMatchObject({ Authorization: "Bearer home-token" });
    expect(JSON.parse(asked.body as string)).toEqual({ code: "123456", name: "phone" });
    expect(w.local.getItem("valk.host.nas")).toBe("nas-token");
    await w.pass(1);
    expect(w.state().hosts.nas).toMatchObject({ status: "open", entry: "nas:7901" });
    expect(w.state().hosts.box.status).toBe("open");
  });

  it("again keeps one entry of it, with the new port and token", async () => {
    w.http["/hosts/box/api/pair"] = { body: { token: "box-2" } };
    await w.store.addHost("box:7999", "1", "phone");
    await w.pass(1);
    expect(w.state().hostList).toEqual(["box:7999"]);
    expect(w.box.socket!.protocols[2]).toBe("host.box-2");
  });

  it.each([
    [{ status: 403, body: "wrong code" }, "wrong code"],
    [{ status: 500 }, "HTTP 500"],
    [{ status: 404 }, "can't pair a host yet"],
    [{ body: {} }, "the host sent no token"],
  ])("that fails (%j) keeps no token", async (reply, why) => {
    w.http["/hosts/nas/api/pair"] = reply;
    await expect(w.store.addHost("nas", "1", "phone")).rejects.toThrow(why);
    expect(w.local.getItem("valk.host.nas")).toBeNull();
    expect(w.state().hosts.nas).toMatchObject({ paired: false, status: null });
  });

  it("needs this device paired, and home there", async () => {
    w.home.answers.hosts = { t: "done" };
    await expect(w.store.addHost("nas", "1", "phone")).rejects.toThrow("unexpected reply");
    await expect(w.store.setChatHost("box")).rejects.toThrow("unexpected reply");
    w.store.forgetToken();
    await expect(w.store.addHost("nas", "1", "phone")).rejects.toThrow("pair this device first");
    await expect(w.store.removeHost("box")).rejects.toThrow("not connected");
  });
});

describe("removing a host", () => {
  it("forgets its token, its cards and its page", async () => {
    w.box.answers.dump = { t: "text", text: "Go?\n❯ 1. Yes\n  2. No\n" };
    w.box.push({ t: "queue", items: [waiting(1)] });
    await w.store.open(1, "box");
    await w.pass();
    expect(Object.keys(w.state().prompts)).toEqual(["1@box"]);
    await w.store.removeHost("box");
    expect([hosts(), w.state().prompts, w.location.hash]).toEqual([[], {}, "#/"]);
    expect(w.local.getItem("valk.host.box")).toBeNull();
    expect(w.home.got("hosts")).toEqual([{ t: "hosts", set: [] }]);
    w.box.sent = [];
    await w.pass(20_000);
    expect(w.box.sent).toEqual([]);
  });

  it("on another device is followed here", async () => {
    w.home.answers.hosts = { t: "hosts", hosts: [] };
    await w.store.loadHosts();
    expect([hosts(), w.box.socket!.readyState]).toEqual([[], 3]);
  });
});

describe("pushes from another host", () => {
  it("are turned on with this browser's token for it", async () => {
    w.http["/hosts/box/api/watch"] = {};
    w.http["/api/watching"] = { body: { hosts: ["box", 7] } };
    await w.store.turnOnPushes("box");
    expect(JSON.parse(auth("/hosts/box/api/watch")!.body as string)).toEqual({ token: "box-token" });
    expect(w.state().watching).toEqual(["box"]);
  });

  it("say why they can't be", async () => {
    await expect(w.store.turnOnPushes("nas")).rejects.toThrow("pair with nas first");
    await expect(w.store.turnOnPushes("box")).rejects.toThrow("can't relay pushes yet");
    w.http["/hosts/box/api/watch"] = { status: 502, body: "box is asleep" };
    await expect(w.store.turnOnPushes("box")).rejects.toThrow("box is asleep");
    w.store.forgetToken();
    await expect(w.store.turnOnPushes("box")).rejects.toThrow("pair this device first");
  });
});

describe("a file for the agent", () => {
  it("goes to the machine its session runs on", async () => {
    const file = new File(["x"], "a b.txt", { type: "text/plain" });
    w.http["/hosts/box/api/upload?name=a%20b.txt"] = { body: { path: "/box/a b.txt" } };
    w.http["/api/upload?name=a%20b.txt"] = { body: { path: "/home/a b.txt" } };
    expect(await w.store.sendFile(file)).toBe("/home/a b.txt");
    await w.store.open(1, "box");
    expect(await w.store.sendFile(file)).toBe("/box/a b.txt");
    w.store.forgetToken();
    await expect(w.store.sendFile(file)).rejects.toThrow("pair this device first");
  });
});

describe("notifications", () => {
  /** A browser that can, once allowed; `sub` is its subscription. */
  const browser = (answer: string) => {
    let sub: object | null = null;
    const made = { endpoint: "e", options: {}, toJSON: () => ({ endpoint: "e" }), unsubscribe: async () => void (sub = null) };
    const permission = { permission: "default", requestPermission: async () => (permission.permission = answer) };
    vi.stubGlobal("Notification", permission);
    Object.assign(w.window, { isSecureContext: true, PushManager: 1, Notification: permission });
    const reg = { pushManager: { getSubscription: async () => sub, subscribe: async () => (sub = made) }, getNotifications: async () => [] };
    Object.assign(navigator, { serviceWorker: { ready: Promise.resolve(reg), getRegistration: async () => reg } });
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    w.http["/api/push"] = { body: { key: "AQAB" } };
    w.http["/api/push/subscribe"] = {};
    w.http["/api/push/unsubscribe"] = {};
  };

  it("go on and off from Settings", async () => {
    browser("granted");
    await w.store.turnOnPush();
    expect([w.state().push, w.toast(), w.state().pushBusy]).toEqual(["on", "Notifications on", false]);
    expect(JSON.parse(auth("/api/push/subscribe")!.body as string)).toEqual({ endpoint: "e" });
    await w.store.turnOffPush();
    expect([w.state().push, w.toast()]).toEqual(["off", "Notifications off"]);
    await w.store.checkPush();
    expect(w.state().push).toBe("off");
  });

  it("denied stay off, and a failure says why", async () => {
    browser("denied");
    await w.store.turnOnPush();
    expect(w.state().push).toBe("denied");
    browser("granted");
    w.http["/api/push"] = { status: 503, body: "off on this server" };
    await w.store.turnOnPush();
    expect(w.toast()).toBe("Couldn't turn on notifications: off on this server");
    expect(w.state().pushBusy).toBe(false);
  });

  it.each([
    [{ body: { sent: 1, errors: [] } }, "Sent. It should arrive in a moment"],
    [{ body: { sent: 0, errors: ["BadWebPushTopic"] } }, "Not sent: BadWebPushTopic"],
    [{ body: { sent: 0, errors: [] } }, "Not sent: this device isn't subscribed"],
    [{ status: 500, body: "broken" }, "Test failed: broken"],
  ])("tested (%j) say how it went", async (reply, says) => {
    w.http["/api/push/test"] = reply;
    await w.store.sendTestPush();
    expect(w.toast()).toBe(says);
  });

  it("need a paired device", async () => {
    w.store.forgetToken();
    w.asked.length = 0;
    await Promise.all([w.store.turnOnPush(), w.store.turnOffPush(), w.store.sendTestPush(), w.store.checkPush()]);
    expect(w.asked).toEqual([]);
  });
});

describe("installing the app", () => {
  it("keeps the browser's offer for the button", async () => {
    const offer = { preventDefault: vi.fn(), prompt: vi.fn(async () => {}) };
    w.window.fire("beforeinstallprompt", offer);
    expect([w.state().canInstall, offer.preventDefault.mock.calls.length]).toEqual([true, 1]);
    await w.store.install();
    expect([w.state().canInstall, offer.prompt.mock.calls.length]).toEqual([false, 1]);
  });
});
