// What you did shows at once; the daemon hears when the Undo is gone, and what
// it refuses is taken back.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { item, proposal, start, stop, waiting, type World } from "./store.testkit";

let w: World;
beforeEach(async () => {
  w = await start();
  for (const d of [w.home, w.box]) {
    d.push({ t: "items", items: [item(1), item(2), item(3, { status: "proposed" })] });
    d.push({ t: "proposals", items: [proposal(1), proposal(2)] });
    d.answers.change_item = { t: "item", item: {} };
  }
});
afterEach(stop);

const HOLD = 8_000;
// Each host, and the one whose item of the same number must be left alone.
const HOSTS = [["", "home", "box"], ["box", "box", "home"]] as const;
const statuses = (host = "") => w.store.itemsOn(w.state(), host).map((i) => i.status);
const proposed = (host = "") => w.store.proposalsOn(w.state(), host).map((d) => d.id);
const undo = () => w.state().toast!.action!;
const change = (id: number, status: string) => ({ t: "change_item", id, change: { do: "status", status } });

describe.each(HOSTS)("a held change on host %j", (host, at, other) => {
  afterEach(() => expect([w[other].got("change_item"), w[other].got("review"), w[other].got("delete_item")]).toEqual([[], [], []]));

  it("shows at once, and is sent when the Undo runs out", async () => {
    let sent = 0;
    w.store.decide(proposal(1) as never, "accept", () => sent++, host);
    expect(proposed(host)).toEqual([2]);
    expect(w.toast()).toBe("Accepted #1");
    expect(undo().label).toBe("Undo");
    await w.pass(HOLD - 1);
    expect([w[at].got("review"), sent]).toEqual([[], 0]);
    await w.pass(1);
    expect(w[at].got("review")).toEqual([{ t: "review", project: "/app", id: 1, action: { a: "accept" }, seen: 101 }]);
    expect(sent).toBe(1);
  });

  it("never reaches the daemon when undone", async () => {
    w.store.setStatus(1, "dropped", host);
    expect(statuses(host)).toEqual(["dropped", "open", "proposed"]);
    undo().run();
    expect(statuses(host)).toEqual(["open", "open", "proposed"]);
    await w.pass(HOLD * 2);
    expect(w[at].got("change_item")).toEqual([]);
  });

  it("leaves the next one its whole Undo when undone", async () => {
    w.store.setStatus(1, "dropped", host);
    undo().run();
    await w.pass(HOLD / 2);
    w.store.setStatus(2, "dropped", host);
    await w.pass(HOLD - 1);
    expect(w[at].got("change_item")).toEqual([]);
    await w.pass(1);
    expect(w[at].got("change_item")).toEqual([change(2, "dropped")]);
  });

  it("is sent when another takes its Undo, which then comes too late", async () => {
    w.store.setStatus(1, "dropped", host);
    const first = undo();
    w.store.setStatus(2, "shipped", host);
    await w.pass();
    expect(w[at].got("change_item")).toEqual([change(1, "dropped")]);
    first.run();
    await w.pass(HOLD);
    expect(w[at].got("change_item")).toEqual([change(1, "dropped"), change(2, "shipped")]);
    expect(w.toast()).toBe("Too late: it was sent");
  });

  it.each(["hidden", "left"])("is sent when the page is %s, and stops offering the Undo", async (how) => {
    w.store.setStatus(1, "dropped", host);
    if (how === "hidden") {
      w.document.visibilityState = "hidden";
      w.document.fire("visibilitychange");
    } else w.window.fire("pagehide");
    await w.pass();
    expect(w[at].got("change_item")).toEqual([change(1, "dropped")]);
    expect(w.state().toast).toBeNull();
    w.window.fire("pagehide");
    await w.pass(HOLD);
    expect(w[at].got("change_item")).toHaveLength(1);
  });

  it("keeps its Undo when something else has news, which waits", async () => {
    w.store.setStatus(1, "dropped", host);
    w.store.toast("backup done");
    expect(w.toast()).toBe("Dropped #1");
    undo().run();
    expect(w.toast()).toBe("backup done");
    w.store.setStatus(1, "dropped", host);
    w.store.toast("another");
    await w.pass(HOLD);
    expect(w.toast()).toBe("another");
  });
});

describe("a sent change", () => {
  it("stays drawn over the daemon's older lists until it lands", async () => {
    w.store.setStatus(1, "dropped");
    await w.pass(HOLD);
    w.home.push({ t: "items", items: [item(1), item(2)] });
    expect(statuses()).toEqual(["dropped", "open"]);
    w.home.push({ t: "items", items: [item(1, { status: "dropped" }), item(2)] });
    // Landed: what the daemon says next is what shows.
    w.home.push({ t: "items", items: [item(1), item(2)] });
    expect(statuses()).toEqual(["open", "open"]);
  });

  it("gives way to the daemon after a few seconds, should it say otherwise", async () => {
    w.store.setStatus(1, "dropped");
    await w.pass(HOLD);
    expect(statuses()[0]).toBe("dropped");
    await w.pass(5_000);
    expect(statuses()[0]).toBe("open");
  });

  it("is taken back when the connection went meanwhile", async () => {
    w.store.setStatus(1, "dropped");
    w.store.forgetToken();
    await w.pass(HOLD);
    expect(statuses()[0]).toBe("open");
    expect(w.toast()).toBe("Couldn't: not connected");
  });
});

describe("a change on another host", () => {
  it("leaves home's of the same number alone, shown and sent", async () => {
    w.store.setStatus(1, "dropped", "box");
    w.store.decide(proposal(2) as never, "reject", undefined, "box");
    expect([statuses("box")[0], statuses()[0]]).toEqual(["dropped", "open"]);
    expect([proposed("box"), proposed()]).toEqual([[1], [1, 2]]);
    await w.pass(HOLD);
    expect(w.box.got("change_item")).toEqual([change(1, "dropped")]);
    expect(w.box.got("review")).toMatchObject([{ id: 2, action: { a: "reject" } }]);
    expect([w.home.got("change_item"), w.home.got("review")]).toEqual([[], []]);
  });

  it("isn't sent home once that host is gone", async () => {
    w.store.setStatus(1, "dropped", "box");
    await w.store.removeHost("box");
    await w.pass(HOLD);
    expect(w.toast()).toBe("Couldn't: box isn't connected");
    expect(w.home.got("change_item")).toEqual([]);
  });
});

describe.each(HOSTS)("a delete on host %j", (host, at, other) => {
  const ids = (of = host as string) => w.store.itemsOn(w.state(), of).map((i) => i.id);

  it("is taken back when the daemon refuses, saying why", async () => {
    w[at].answers.delete_item = new Error("its worktree has changes");
    w.store.removeItem(1, host);
    expect([ids(), ids(host ? "" : "box")]).toEqual([[2, 3], [1, 2, 3]]);
    await w.pass(HOLD);
    expect(ids()).toEqual([1, 2, 3]);
    expect(w.toast()).toBe("Couldn't: its worktree has changes");
  });

  it("reaches that host alone, and passes on what it said", async () => {
    w[at].answers.delete_item = { t: "item", item: {}, note: "took its worktree away" };
    w.store.removeItem(1, host);
    await w.pass(HOLD);
    expect(w[at].got("delete_item")).toEqual([{ t: "delete_item", id: 1 }]);
    expect(w[other].got("delete_item")).toEqual([]);
    expect(w.toast()).toBe("took its worktree away");
  });
});

describe.each(HOSTS)("several at once on host %j", (host, at, other) => {
  afterEach(() => expect(w[other].got("change_item")).toEqual([]));

  it("share one Undo", async () => {
    w.store.setStatuses([1, 2], "dropped", host);
    expect([w.toast(), statuses(host)]).toEqual(["Dropped 2", ["dropped", "dropped", "proposed"]]);
    undo().run();
    expect(statuses(host)).toEqual(["open", "open", "proposed"]);
    await w.pass(HOLD);
    expect(w[at].got("change_item")).toEqual([]);
  });

  it("are each sent, their notes said together", async () => {
    w[at].answers.change_item = (m) => ({ t: "item", item: {}, note: m.id === 2 ? null : `kept ${m.id}` });
    w.store.setStatuses([1, 2, 3], "open", host);
    expect(w.toast()).toBe("Kept 3");
    await w.pass(HOLD);
    expect(w[at].got("change_item").map((m) => m.id)).toEqual([1, 2, 3]);
    expect(w.toast()).toBe("kept 1 · kept 3");
  });

  it.each(["hidden", "left"])("are all sent before the page is %s, no reply awaited", (how) => {
    w[at].holding = true;
    w.store.setStatuses([1, 2, 3], "open", host);
    if (how === "hidden") {
      w.document.visibilityState = "hidden";
      w.document.fire("visibilitychange");
    } else w.window.fire("pagehide");
    // Nothing runs after this: the page is gone.
    expect(w[at].got("change_item")).toEqual([change(1, "open"), change(2, "open"), change(3, "open")]);
  });

  it("are each tried when one is refused, which is said once all have answered", async () => {
    w[at].answers.change_item = (m) => (m.id === 1 ? new Error("an agent is on it") : { t: "item", item: {} });
    w[at].holding = true;
    w.store.setStatuses([1, 2], "dropped", host);
    await w.pass(HOLD);
    expect(w[at].got("change_item").map((m) => m.id)).toEqual([1, 2]);
    expect(statuses(host)).toEqual(["dropped", "dropped", "proposed"]);
    // The daemon pushes what did change ahead of its answers here.
    w[at].push({ t: "items", items: [item(1), item(2, { status: "dropped" }), item(3, { status: "proposed" })] });
    w[at].release();
    await w.pass();
    expect(statuses(host)).toEqual(["open", "dropped", "proposed"]);
    expect(w.toast()).toBe("Couldn't: an agent is on it");
  });

  it("of one is a plain change", () => {
    w.store.setStatuses([3], "open", host);
    expect(w.toast()).toBe("Accepted #3");
  });

  it("puts one never accepted back among the proposed", () => {
    w[at].push({ t: "items", items: [item(1, { status: "dropped", unaccepted: true }), item(2, { status: "dropped" })] });
    w.store.setStatuses([1, 2], "open", host);
    expect(statuses(host)).toEqual(["proposed", "open"]);
    undo().run();
    w.store.setStatus(1, "open", host);
    expect(statuses(host)).toEqual(["proposed", "dropped"]);
  });
});

describe("an edit", () => {
  const edit = { do: "edit", title: " new title " } as never;

  it.each([
    ["", "home", "#/backlog/1/edit"],
    ["box", "box", "#/backlog/1@box/edit"],
  ] as const)("refused (%s%s) opens the editor again with it, once", async (host, at, hash) => {
    w[at].answers.change_item = new Error("someone changed it");
    w.store.editItem(1, edit, host);
    expect(w.store.itemsOn(w.state(), host)[0].title).toBe("new title");
    await w.pass(HOLD);
    expect(w.store.itemsOn(w.state(), host)[0].title).toBe("item 1");
    const again = undo();
    expect(again.label).toBe("Edit again");
    again.run();
    expect(w.location.hash).toBe(hash);
    expect(w.store.takeFailedEdit(1, host === "" ? "box" : "")).toBeNull();
    expect(w.store.takeFailedEdit(1, host)).toEqual(edit);
    expect(w.store.takeFailedEdit(1, host)).toBeNull();
  });
});

describe("an agent's proposal", () => {
  const filed = (id: number, more = {}) => item(id, { status: "proposed", by: "claude", ...more });
  const arrives = () => w.home.push({ t: "items", items: [item(1), filed(7)] });

  it("pops up to accept or decline, but not the ones there from the start", async () => {
    expect(w.state().toast).toBeNull();
    arrives();
    expect(w.toast()).toBe("claude proposed #7 item 7");
    const [decline, accept] = w.state().toast!.actions!;
    expect([decline.label, accept.label]).toEqual(["Decline", "Accept"]);
    accept.run();
    expect(statuses()).toEqual(["open", "open"]);
    undo().run();
    decline.run();
    await w.pass(HOLD);
    expect(w.home.got("change_item")).toEqual([change(7, "dropped")]);
  });

  it("answered elsewhere meanwhile isn't answered twice", async () => {
    arrives();
    const accept = w.state().toast!.actions![1];
    w.home.push({ t: "items", items: [item(1), filed(7, { status: "dropped" })] });
    accept.run();
    expect(w.toast()).toBe("#7 was already answered");
    await w.pass(HOLD);
    expect(w.home.got("change_item")).toEqual([]);
  });

  it("opens in home's backlog, whatever host was picked", () => {
    w.store.pickHost("box");
    arrives();
    w.state().toast!.open!();
    expect(w.state()).toMatchObject({ focusItem: 7, picked: "", toast: null });
    expect(w.location.hash).toBe("#/backlog");
  });

  it("on another host doesn't pop up here", () => {
    w.box.push({ t: "items", items: [filed(8)] });
    expect(w.state().toast).toBeNull();
  });
});

describe("a finished session looked at", () => {
  it.each([["", "home"], ["box", "box"]] as const)("leaves the queue at once (%s%s)", async (host, at) => {
    const queue = () => (host ? w.state().hosts.box.queue : w.state().queue).map((q) => q.session);
    for (const d of [w.home, w.box]) d.push({ t: "queue", items: [waiting(1, 4, "review_ready"), waiting(2, 1, "review_ready")] });
    await w.pass();
    w[at].holding = true;
    const done = w.store.markSeen(waiting(1, 4) as never, host);
    expect(queue()).toEqual([2]);
    w[at].release();
    await done;
    expect(w[at].got("mark_seen")).toEqual([{ t: "mark_seen", session: 1, seq: 4 }]);
    expect(queue()).toEqual([2]);
    // Refused, it's back.
    w[at].answers.mark_seen = new Error("no");
    await w.store.markSeen(waiting(2, 1) as never, host);
    expect(queue()).toContain(2);
    expect((at === "home" ? w.box : w.home).got("mark_seen")).toEqual([]);
  });
});
