// Moving a session (#638): shown at once, sent by tab, and no list from before
// the move puts it back.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { session, start, stop, type World } from "./store.testkit";

let w: World;
beforeEach(async () => void (w = await start()));
afterEach(stop);

const HOSTS = [["", "home", "box"], ["box", "box", "home"]] as const;

describe.each(HOSTS)("on host %j", (host, at, other) => {
  const ids = () => w.store.sessionsOn(w.state(), host).map((s) => s.id);
  const lists = (order: number[], layouts?: object[]) =>
    void (w[at].answers.list = { t: "sessions", sessions: order.map((id) => session(id)), ...(layouts && { layouts }) });
  const listed = async (order: number[], layouts?: object[]) => {
    lists(order, layouts);
    w[at].push({ t: "queue", items: [] });
    await w.pass();
    w[at].sent = [];
  };

  it("a move shows at once and goes to that host alone", async () => {
    await listed([1, 2, 3]);
    w[at].holding = true;
    void w.store.moveSession(3, 1, host);
    expect(ids()).toEqual([3, 1, 2]);
    lists([3, 1, 2]);
    w[at].release();
    await w.pass();
    expect(w[at].got("move")).toEqual([{ t: "move", session: 3, to: 0 }]);
    expect(w[other].got("move")).toEqual([]);
    expect(ids()).toEqual([3, 1, 2]);
  });

  it("counts a split tab as one", async () => {
    await listed([1, 2, 3], [{ t: "split", a: { t: "leaf", session: 1 }, b: { t: "leaf", session: 2 } }]);
    await w.store.moveSession(2, 3, host);
    expect(w[at].got("move")).toEqual([{ t: "move", session: 2, to: 1 }]);
  });

  it("a list from before the last move doesn't undo it on screen", async () => {
    await listed([1, 2, 3]);
    w[at].holding = true;
    void w.store.moveSession(1, 2, host);
    void w.store.moveSession(1, 3, host);
    // The daemon's list as it was between the two.
    lists([2, 1, 3]);
    w[at].push({ t: "queue", items: [] });
    w[at].release();
    lists([2, 3, 1]);
    expect(ids()).toEqual([2, 3, 1]);
    await w.pass();
    expect(ids()).toEqual([2, 3, 1]);
    expect(w[at].got("move").map((m) => m.to)).toEqual([1, 2]);
    // And lists are read again after.
    await listed([3, 2, 1]);
    expect(ids()).toEqual([3, 2, 1]);
  });

  it("a refused move goes back, and says why", async () => {
    await listed([1, 2]);
    w[at].answers.move = new Error("no session 2");
    await w.store.moveSession(2, 1, host);
    await w.pass();
    expect(ids()).toEqual([1, 2]);
    expect(w.toast()).toBe("Couldn't move it: no session 2");
  });

  it("nowhere to go sends nothing", async () => {
    await listed([1, 2]);
    await w.store.moveSession(1, 1, host);
    await w.store.moveSession(1, 9, host);
    expect(w[at].got("move")).toEqual([]);
  });
});
