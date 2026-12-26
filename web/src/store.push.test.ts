// What each push changes, from home and from another host, and the session,
// chat and Watch pages that follow a conversation.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { item, proposal, session, start, stop, waiting, type World } from "./store.testkit";

let w: World;
beforeEach(async () => void (w = await start()));
afterEach(stop);

/** The lists of one host, home's or box's. */
const lists = (host: string) => (host ? w.state().hosts[host] : w.state()) as ReturnType<World["state"]>;
const HOSTS = [["", "home"], ["box", "box"]] as const;

describe.each(HOSTS)("a push from host %j", (host, at) => {
  const other = host ? "" : "box";
  it.each([
    ["queue", { items: [waiting(1, 1, "idle")], moves: [{ m: 1 }] }, { queue: [waiting(1, 1, "idle")], moves: [{ m: 1 }] }],
    ["items", { items: [item(1)], launches: [{ id: 5 }] }, { items: [item(1)], launches: [{ id: 5 }] }],
    ["proposals", { items: [proposal(1)] }, { proposals: [proposal(1)], proposalPushes: 1 }],
    ["reports", { items: [{ id: 1, read: false }] }, { reports: [{ id: 1, read: false }] }],
    ["jobs", { jobs: [{ job: 1 }], proposals: [{ id: 2 }] }, { jobs: [{ job: 1 }], jobProposals: [{ id: 2 }] }],
    ["disk", { low: [{ path: "/" }] }, { disk: { low: [{ path: "/" }], since: expect.any(Number) } }],
    ["memory", { low: { available: 1, total: 8, hold: 2, reserved: 0 } }, { memory: { available: 1, total: 8, hold: 2, reserved: 0 } }],
  ])("%s shows on that host alone", async (t, says, shows) => {
    const before = lists(other);
    w[at].push({ t, ...says });
    await w.pass();
    expect(lists(host)).toMatchObject(shows);
    for (const k of Object.keys(shows)) expect(lists(other)[k as "items"]).toBe(before[k as "items"]);
  });

  it("that leaves out what's new to the protocol clears it", async () => {
    w[at].push({ t: "queue", items: [], moves: [{ m: 1 }] });
    w[at].push({ t: "items", items: [], launches: [{ id: 5 }] });
    w[at].push({ t: "jobs", jobs: [], proposals: [{ id: 2 }] });
    w[at].push({ t: "queue", items: [] });
    w[at].push({ t: "items", items: [] });
    w[at].push({ t: "jobs", jobs: [] });
    expect(lists(host)).toMatchObject({ moves: [], launches: [], jobProposals: [] });
  });

  it("that memory is no longer short clears it", () => {
    w[at].push({ t: "memory", low: { available: 1 } });
    w[at].push({ t: "memory", low: null });
    expect(lists(host).memory).toBeNull();
  });

  it("of its queue has its sessions listed again", async () => {
    w[at].answers.list = { t: "sessions", sessions: [session(4)] };
    w[at].push({ t: "queue", items: [] });
    await w.pass();
    expect(lists(host).sessions.map((s) => s.id)).toEqual([4]);
    expect(w.store.findSession(w.state(), 4, host)?.name).toBe("s4");
    expect(w.store.findSession(w.state(), 4, other)).toBeUndefined();
  });

  it("is what the per-host screens read", () => {
    const s = w.store;
    w[at].push({ t: "items", items: [item(1)], launches: [{ id: 5 }] });
    w[at].push({ t: "proposals", items: [proposal(1)] });
    w[at].push({ t: "jobs", jobs: [{ job: 1 }], proposals: [{ id: 2 }] });
    const read = (h: string) => {
      const st = w.state();
      return [s.itemsOn(st, h), s.launchesOn(st, h), s.proposalsOn(st, h), s.jobProposalsOn(st, h), s.sessionsOn(st, h)].map((l) => l.length).concat(s.proposalPushesOn(st, h), s.jobsOn(st, h)?.length ?? -1);
    };
    expect(read(host)).toEqual([1, 1, 1, 1, 0, 1, 1]);
    expect(read(other)).toEqual([0, 0, 0, 0, 0, 0, -1]);
    expect(read("nas")).toEqual([0, 0, 0, 0, 0, 0, -1]);
    expect([s.bootOn(w.state(), ""), s.bootOn(w.state(), "box"), s.bootOn(w.state(), "nas")]).toEqual([1, 2, 0]);
    expect([s.statusOn(w.state(), ""), s.statusOn(w.state(), "box"), s.statusOn(w.state(), "nas")]).toEqual(["open", "open", "unpaired"]);
  });

  it("marks a report read at once, and tells that host", async () => {
    for (const d of [w.home, w.box]) d.push({ t: "reports", items: [{ id: 1, read: false }, { id: 2, read: true }] });
    await w.store.readReport(1, host);
    expect(lists(host).reports.map((r) => r.read)).toEqual([true, true]);
    expect(lists(other).reports.map((r) => r.read)).toEqual([false, true]);
    await w.store.readReport(2, host);
    expect(w[at].got("mark_report_read")).toEqual([{ t: "mark_report_read", id: 1 }]);
    w[at].push({ t: "reports", items: [{ id: 1, read: false }] });
    w[at].answers.mark_report_read = new Error("no report 1");
    await w.store.readReport(1, host);
    expect(w.toast()).toBe("no report 1");
  });
});

describe("a push only home sends", () => {
  it("quota, with the other plans", () => {
    w.home.push({ t: "quota", quota: { at: 1 }, plans: [1] });
    expect(w.state()).toMatchObject({ quota: { at: 1 }, plans: [1] });
    w.home.push({ t: "quota", quota: { at: 2 } });
    expect(w.state()).toMatchObject({ quota: { at: 2 }, plans: [] });
    w.box.push({ t: "quota", quota: { at: 3 } });
    expect(w.state().quota).toEqual({ at: 2 });
  });

  it("clipboard: a program copied something", async () => {
    w.home.push({ t: "clipboard", session: 1, text: "abc" });
    await w.pass();
    expect([w.clipboard, w.toast()]).toEqual([["abc"], "copied 3 chars"]);
    // Another host's program doesn't get to.
    w.box.push({ t: "clipboard", session: 1, text: "xyz" });
    await w.pass();
    expect(w.clipboard).toEqual(["abc"]);
  });
});

const update = (y: number, text: string, full = false) => ({ size: { rows: 4, cols: 30 }, full, rows: [{ y, spans: [{ text }] }], cursor: null, modes: { app: y }, title: null });
const chat = (id: number, text: string, reset = false) => ({ t: "chat", session: id, reset, items: [{ id: text, k: "user", text }] });
const texts = () => w.state().chat?.items.map((i) => i.id);
const rows = () => w.state().screen?.rows.map((r) => r.spans.map((s) => (s as { text: string }).text).join(""));

describe("the open session", () => {
  it.each(HOSTS)("on host %j is attached, followed, and drawn from that host only", async (host, at) => {
    const other = host ? w.home : w.box;
    await w.store.open(1, host);
    expect(w[at].got("attach")).toEqual([{ t: "attach", session: 1, size: null }]);
    expect(w[at].got("chat")).toEqual([{ t: "chat", session: 1 }]);
    for (const d of [w[at], other]) {
      d.push({ t: "screen", session: 1, update: update(0, d.name, true) });
      d.push(chat(1, d.name));
    }
    w[at].push({ t: "screen", session: 2, update: update(0, "two", true) });
    w[at].push(chat(2, "two"));
    w.paint();
    expect([rows()?.[0], texts()]).toEqual([at, [at]]);
    other.push({ t: "exited", session: 1, code: 1 });
    expect(w.state().exited).toBeNull();
    w[at].push({ t: "exited", session: 1, code: 3 });
    expect(w.state().exited).toEqual({ code: 3 });
    expect(other.got("attach")).toEqual([]);
  });

  it("draws once a frame, missing nothing in between", async () => {
    await w.store.open(1);
    w.home.push({ t: "screen", session: 1, update: update(0, "a", true) });
    w.home.push({ t: "screen", session: 1, update: update(1, "b") });
    expect(w.state().screen).toBeNull();
    expect(w.store.openModes()).toEqual({ app: 1 });
    w.paint();
    expect(rows()).toEqual(["a", "b", "", ""]);
    // A covered window gets no frames: a moment later it's drawn anyway.
    w.home.push({ t: "screen", session: 1, update: update(2, "c") });
    await w.pass(100);
    expect(rows()).toEqual(["a", "b", "c", ""]);
  });

  it("left for another host's, is let go there", async () => {
    await w.store.open(1);
    w.home.push({ t: "screen", session: 1, update: update(0, "a", true) });
    await w.store.open(1, "box");
    w.paint();
    expect(w.state()).toMatchObject({ openId: 1, openHost: "box", screen: null, chat: null });
    expect(w.home.got("chat").at(-1)).toEqual({ t: "chat", session: null });
    expect(w.home.got("detach")).toHaveLength(1);
    await w.store.open(1, "box");
    expect(w.box.got("attach")).toHaveLength(1);
    await w.store.close();
    expect(w.state()).toMatchObject({ openId: null, openHost: "" });
    expect(w.box.got("detach")).toHaveLength(1);
    await w.store.close();
    expect(w.box.got("detach")).toHaveLength(1);
  });

  // #636: the daemon takes a shell, or anything that succeeded, off its list.
  it.each(HOSTS)("on host %j is gone once it exits and leaves the list", async (host, at) => {
    w[at].answers.list = { t: "sessions", sessions: [session(1), session(2)] };
    await w.pass(2_000);
    await w.store.open(1, host);
    await w.pass(2_000);
    expect(w.state().openGone).toBe(false);
    w[at].answers.list = { t: "sessions", sessions: [session(2)] };
    w[at].push({ t: "exited", session: 1, code: 0 });
    // Asked at once, not at the next two-second list.
    await w.pass();
    expect(w.state().openGone).toBe(true);
    await w.store.open(2, host);
    await w.pass(2_000);
    expect(w.state().openGone).toBe(false);
  });

  it.each(HOSTS)("on host %j is gone when it was closed elsewhere", async (host, at) => {
    w[at].answers.list = { t: "sessions", sessions: [session(1)] };
    await w.store.open(1, host);
    await w.pass(2_000);
    w[at].answers.list = { t: "sessions", sessions: [] };
    await w.pass(2_000);
    expect(w.state().openGone).toBe(true);
    await w.store.close();
    expect(w.state().openGone).toBe(false);
  });

  it("that failed stays: it's still listed", async () => {
    w.home.answers.list = { t: "sessions", sessions: [session(1)] };
    await w.store.open(1);
    w.home.push({ t: "exited", session: 1, code: 3 });
    await w.pass(2_000);
    expect(w.state()).toMatchObject({ exited: { code: 3 }, openGone: false });
  });

  it("isn't gone for a list it was never in, another host's, or a lost connection", async () => {
    await w.store.open(1, "box");
    await w.pass(2_000);
    expect(w.state().openGone).toBe(false);
    w.box.answers.list = { t: "sessions", sessions: [session(1)] };
    await w.pass(2_000);
    w.box.drop();
    await w.pass(500);
    expect(w.state().openGone).toBe(false);
  });

  it("that can't be opened says why", async () => {
    w.home.answers.attach = new Error("no session 1");
    await w.store.open(1);
    expect(w.toast()).toBe("can't open: no session 1");
  });

  it.each(HOSTS)("on host %j is attached and followed again after a reconnect", async (host, at) => {
    await w.store.open(1, host);
    w.store.followWatch([{ id: 2, host }]);
    w[at].drop();
    w[at].sent = [];
    await w.pass(1_000);
    expect(w[at].got("attach")).toEqual([{ t: "attach", session: 1, size: null }]);
    expect(w[at].got("chat")).toEqual([{ t: "chat", session: 1 }]);
    expect(w[at].got("follow_board")).toEqual([{ t: "follow_board", sessions: [2] }]);
    expect(w[at].got("watch_queue")).toHaveLength(1);
    // Opened while it's down, it waits for that too.
    w[at].drop();
    w[at].sent = [];
    await w.store.open(3, host);
    expect(w[at].got("attach")).toEqual([]);
    await w.pass(2_000);
    expect(w[at].got("attach")).toEqual([{ t: "attach", session: 3, size: null }]);
  });

  it("reads its choices and their question off the screen", async () => {
    expect([w.store.openChoices(null), w.store.openQuestion(null)]).toEqual([[], null]);
    await w.store.open(1);
    const lines = ["Ship it?", "❯ 1. Yes", "  2. No", ""];
    const full = { ...update(0, "", true), rows: lines.map((text, y) => ({ y, spans: [{ text }] })) };
    w.home.push({ t: "screen", session: 1, update: full });
    w.paint();
    expect(w.store.openChoices(w.state().screen).map((c) => c.label)).toEqual(["Yes", "No"]);
    expect(w.store.openQuestion(w.state().screen)).toBe("Ship it?");
  });

  it("has its history a page at a time", async () => {
    const page = { t: "scrollback", from_top: 0, history: 9, rows: [] };
    w.home.answers.scrollback = page;
    expect(await w.store.scrollback({ up: 1 } as never)).toBeNull();
    await w.store.open(1);
    expect(await w.store.scrollback({ up: 1 } as never)).toEqual(page);
    expect(w.home.got("scrollback")).toEqual([{ t: "scrollback", session: 1, anchor: { up: 1 } }]);
    // One that comes after you left is another session's.
    w.home.holding = true;
    const late = w.store.scrollback({ up: 1 } as never);
    void w.store.open(2);
    w.home.release();
    expect(await late).toBeNull();
    w.home.answers.scrollback = new Error("no");
    expect(await w.store.scrollback({ up: 1 } as never)).toBeNull();
  });
});

describe("two hosts' sessions of one number", () => {
  it("a page of history that comes late isn't drawn for the other's", async () => {
    await w.store.open(1);
    w.home.answers.scrollback = { t: "scrollback", from_top: 0, history: 1, rows: [] };
    w.home.holding = true;
    const late = w.store.scrollback({ up: 1 } as never);
    void w.store.open(1, "box");
    w.home.release();
    expect(await late).toBeNull();
  });

  it("one launched is told the colors on its own host", async () => {
    w.box.answers.answer_launch = { t: "session", info: { id: 12 } };
    await w.store.answerLaunch({ id: 5, project: "/app" } as never, true, "box");
    expect([w.home.got("term_colors"), w.box.got("term_colors").length]).toEqual([[], 1]);
  });
});

describe("an ended chat", () => {
  it("is read from its host, and asked for again after a reconnect", async () => {
    await w.store.open(1);
    w.store.openPast("7-1");
    expect(w.state()).toMatchObject({ openId: null, pastChat: { key: "7-1", host: "", chat: null } });
    w.home.push({ ...chat(0, "hello"), past: "7-2" });
    expect(w.state().pastChat?.chat).toBeNull();
    w.home.push({ ...chat(0, "hello"), past: "7-1" });
    expect(w.state().pastChat?.chat?.items).toHaveLength(1);
    w.home.sent = [];
    w.store.openPast("7-1");
    expect(w.home.got("chat")).toEqual([]);
    w.home.drop();
    await w.pass(1_000);
    expect(w.home.got("chat")).toEqual([{ t: "chat", session: null, past: "7-1" }]);
    w.store.openPast("7-1", "box");
    w.box.drop();
    w.box.sent = [];
    await w.pass(1_000);
    expect(w.box.got("chat")).toEqual([{ t: "chat", session: null, past: "7-1" }]);
  });

  it("closed under a session just opened leaves that one followed", async () => {
    w.store.openPast("7-1");
    await w.store.open(1);
    w.home.sent = [];
    w.store.closePast();
    w.store.closePast();
    expect([w.state().pastChat, w.home.got("chat")]).toEqual([null, []]);
  });
});

describe("Watch", () => {
  it("follows each session on its own host, and says so once", () => {
    w.store.followWatch([{ id: 1, host: "" }, { id: 1, host: "box" }, { id: 2, host: "box" }]);
    expect(w.home.got("follow_board")).toEqual([{ t: "follow_board", sessions: [1] }]);
    expect(w.box.got("follow_board")).toEqual([{ t: "follow_board", sessions: [1, 2] }]);
    w.home.push({ ...chat(1, "home"), t: "board_chat" });
    w.home.push({ ...chat(2, "unasked"), t: "board_chat" });
    w.box.push({ ...chat(1, "box"), t: "board_chat" });
    const shown = () => Object.fromEntries(Object.entries(w.state().watchChats).map(([k, c]) => [k, c.items[0].id]));
    expect(shown()).toEqual({ "1": "home", "1@box": "box" });
    w.store.followWatch([{ id: 1, host: "" }]);
    expect(shown()).toEqual({ "1": "home" });
    expect(w.home.got("follow_board")).toHaveLength(1);
    expect(w.box.got("follow_board").at(-1)).toEqual({ t: "follow_board", sessions: [] });
  });

  it("holds four across every host", async () => {
    const on = (id: number) => ({ ...session(id), board: id });
    w.home.answers.list = { t: "sessions", sessions: [on(1), on(2), session(5)] };
    w.box.answers.list = { t: "sessions", sessions: [on(1), session(2)] };
    await w.store.refresh();
    await w.pass();
    expect(w.store.watchedNow()).toHaveLength(3);
    await w.store.setWatch(2, true, "box");
    expect(w.box.got("board")).toEqual([{ t: "board", session: 2, on: true }]);
    expect(w.toast()).toBe("Watching s2");
    w.state().toast!.action!.run();
    expect(w.location.hash).toBe("#/work/watch");
    w.box.answers.list = { t: "sessions", sessions: [on(1), on(2)] };
    await w.store.refresh();
    await w.pass();
    await w.store.setWatch(5, true);
    expect(w.toast()).toMatch(/^Watch holds 4/);
    expect(w.home.got("board")).toEqual([]);
    await w.store.setWatch(1, false);
    expect([w.toast(), w.state().toast!.action]).toEqual(["Stopped watching s1", undefined]);
    w.home.answers.board = new Error("full");
    await w.store.setWatch(2, false);
    expect(w.toast()).toBe("full");
    await w.store.setWatch(2, false, "nas");
    expect(w.toast()).toBe("not connected to nas");
  });
});

describe("unread docs", () => {
  it("are counted from home, and cleared by opening its list", async () => {
    w.home.answers.docs = { t: "docs", docs: [], unread: 3 };
    await w.store.refreshUnreadDocs();
    expect(w.home.got("docs")).toEqual([{ t: "docs", count_only: true }]);
    w.store.docsSeen(5, "box");
    expect(w.state().unreadDocs).toBe(3);
    w.home.answers.docs = new Error("no");
    await w.store.refreshUnreadDocs();
    expect(w.state().unreadDocs).toBe(3);
    w.store.docsSeen(6);
    expect(w.state().unreadDocs).toBe(0);
    expect([w.home.got("docs_seen"), w.box.got("docs_seen")]).toEqual([[{ t: "docs_seen", at: 6 }], [{ t: "docs_seen", at: 5 }]]);
  });
});
