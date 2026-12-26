// Answering a prompt: the right keys, to the right session on the right host,
// and never taken for sent when they weren't.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Choice } from "./lib/choices";
import { session, start, stop, waiting, type World } from "./store.testkit";

let w: World;
beforeEach(async () => {
  w = await start();
  for (const d of [w.home, w.box]) d.answers.list = { t: "sessions", sessions: [session(1), session(2), session(3)] };
  await w.store.refresh();
  await w.pass();
});
afterEach(stop);

const SCREEN = "$ rm -rf build\n\nDo you want to proceed?\n❯ 1. Yes\n  2. Yes, and don't ask again\n  3. No\n";
const choices: Choice[] = [
  { n: 1, label: "Yes", selected: true },
  { n: 2, label: "Always", selected: false },
  { n: 3, label: "No", selected: false },
];
const HOSTS = [["", "home", "box"], ["box", "box", "home"]] as const;
const key = (id: number, host: string) => (host ? `${id}@${host}` : `${id}`);

describe.each(HOSTS)("an answer on host %j", (host, at, other) => {
  it("moves the cursor there and presses Enter, one key at a time", async () => {
    const done = w.store.answer(1, choices, choices[2], host);
    await w.pass();
    expect(w[at].typed(1)).toEqual(["\x1b[B"]);
    await w.pass(70);
    expect(w[at].typed(1)).toEqual(["\x1b[B", "\x1b[B"]);
    await w.pass(70);
    await done;
    expect(w[at].typed(1)).toEqual(["\x1b[B", "\x1b[B", "\r"]);
    expect(w.toast()).toBe("No ✓");
    expect(w[other].got("input")).toEqual([]);
  });

  it("dims the buttons from the tap till the screen has moved on", async () => {
    w[at].holding = true;
    const done = w.store.answer(1, choices, choices[0], host);
    expect(w.state().answering[key(1, host)]).toMatchObject({ label: "Yes", done: false, seq: 1 });
    // A second tap sends nothing.
    await w.store.answer(1, choices, choices[2], host);
    expect(w[at].typed(1)).toEqual(["\r"]);
    w[at].release();
    await done;
    expect(w.state().answering[key(1, host)].done).toBe(true);
    await w.pass(4_000);
    expect(w.state().answering).toEqual({});
  });

  it("isn't taken for sent when the daemon doesn't confirm it", async () => {
    w[at].answers.hello = new Error("gone");
    await w.store.answer(1, choices, choices[0], host);
    expect(w.toast()).toBe("Didn't go through; try again");
    expect(w.state().answering).toEqual({});
  });

  it("stops where the connection drops", async () => {
    const done = w.store.answer(1, choices, choices[2], host);
    await w.pass();
    w[at].drop();
    await w.pass(200);
    await done;
    expect(w[at].typed(1)).toEqual(["\x1b[B"]);
    expect(w.toast()).toBe("Didn't go through; try again");
  });
});

describe("a prompt with no cursor on it", () => {
  it.each(HOSTS)("is answered by number on host %j", async (host, at, other) => {
    const plain = choices.map((c) => ({ ...c, selected: false }));
    await w.store.answer(1, plain, plain[1], host);
    expect(w[at].typed(1)).toEqual(["2"]);
    expect(w[other].got("input")).toEqual([]);
    w[at].drop();
    await w.store.answer(2, plain, plain[1], host);
    expect(w.toast()).toBe("Didn't go through; try again");
  });
});

describe("the choices of waiting sessions", () => {
  it.each(HOSTS)("are read off their screens on host %j, once a prompt", async (host, at, other) => {
    w[at].answers.dump = { t: "text", text: SCREEN };
    w[at].push({ t: "queue", items: [waiting(1), waiting(2, 1, "review_ready")] });
    await w.pass();
    const got = w.state().prompts[key(1, host)];
    expect(got.choices.map((c) => c.label)).toEqual(["Yes", "Yes, and don't ask again", "No"]);
    expect(got.context).toBe("rm -rf build");
    expect(Object.keys(w.state().prompts)).toEqual([key(1, host)]);
    w[at].push({ t: "queue", items: [waiting(1)] });
    await w.pass();
    expect(w[at].got("dump")).toEqual([{ t: "dump", session: 1 }]);
    w[at].push({ t: "queue", items: [waiting(1, 2)] });
    await w.pass();
    expect(w[at].got("dump")).toHaveLength(2);
    expect(w[other].got("dump")).toEqual([]);
  });

  it("of one host stay when another's change or it drops", async () => {
    for (const d of [w.home, w.box]) {
      d.answers.dump = { t: "text", text: SCREEN };
      d.push({ t: "queue", items: [waiting(1)] });
    }
    await w.pass();
    expect(Object.keys(w.state().prompts).sort()).toEqual(["1", "1@box"]);
    w.home.push({ t: "queue", items: [] });
    await w.pass();
    expect(Object.keys(w.state().prompts)).toEqual(["1@box"]);
    w.home.push({ t: "queue", items: [waiting(1)] });
    await w.pass();
    w.box.drop();
    expect(Object.keys(w.state().prompts)).toEqual(["1"]);
  });

  it("an older read never replaces a newer prompt", async () => {
    let asks = "old";
    w.home.answers.dump = (m) => ({ t: "text", text: `Go?\n❯ 1. Yes ${m.session === 1 ? asks : ""}\n  2. No\n` });
    const receive = w.home.receive.bind(w.home);
    w.home.receive = (m) => void setTimeout(() => receive(m), 10);
    w.home.push({ t: "queue", items: [waiting(1, 1), waiting(2), waiting(3)] });
    await w.pass(12);
    asks = "new";
    w.home.push({ t: "queue", items: [waiting(1, 2)] });
    await w.pass(500);
    expect(w.state().prompts["1"].choices[0].label).toBe("Yes new");
  });

  // A tap on one would answer the prompt that's there now (#624).
  it.each(HOSTS)("go as soon as a newer prompt is there on host %j, before it's read", async (host, at, other) => {
    for (const d of [w.home, w.box]) {
      d.answers.dump = { t: "text", text: SCREEN };
      d.push({ t: "queue", items: [waiting(1), waiting(2)] });
    }
    await w.pass();
    w[at].holding = true;
    w[at].push({ t: "queue", items: [waiting(1, 2), waiting(2)] });
    const otherHost = other === "home" ? "" : "box";
    expect(Object.keys(w.state().prompts).sort()).toEqual([key(2, host), key(1, otherHost), key(2, otherHost)].sort());
    w[at].release();
    await w.pass();
    expect(w.state().prompts[key(1, host)].seq).toBe(2);
  });

  it("come even when the cards have yet to glide into place", async () => {
    w.home.answers.dump = { t: "text", text: SCREEN };
    w.home.push({ t: "queue", items: [waiting(2), waiting(1)] });
    await w.pass();
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    let draw = () => {};
    Object.assign(w.document, {
      querySelector: () => ({}),
      startViewTransition: (update: () => void) => ((draw = update), { ready: Promise.resolve(), finished: Promise.resolve() }),
    });
    w.home.push({ t: "queue", items: [waiting(1, 2), waiting(2)] });
    await w.pass();
    // Not drawn yet, but its buttons are the new prompt's.
    expect(w.state().queue.map((q) => q.session)).toEqual([2, 1]);
    expect(w.state().prompts["1"].seq).toBe(2);
    draw();
    expect(w.state().queue.map((q) => q.session)).toEqual([1, 2]);
  });

  it("still come when the queue changes faster than the screens are read", async () => {
    w.home.answers.dump = { t: "text", text: SCREEN };
    const receive = w.home.receive.bind(w.home);
    w.home.receive = (m) => void setTimeout(() => receive(m), 10);
    for (let i = 0; i < 6; i++) {
      w.home.push({ t: "queue", items: [waiting(1), waiting(2), waiting(3)] });
      await w.pass(12);
    }
    expect(Object.keys(w.state().prompts)).toEqual(["1", "2", "3"]);
  });

  it("aren't shown for one answered while its screen was read", async () => {
    w.home.answers.dump = { t: "text", text: SCREEN };
    w.home.holding = true;
    w.home.push({ t: "queue", items: [waiting(1)] });
    w.home.push({ t: "queue", items: [waiting(1, 2, "working")] });
    w.home.release();
    await w.pass();
    expect(w.state().prompts).toEqual({});
  });

  it("are none when the screen can't be read", async () => {
    w.home.answers.dump = new Error("no");
    w.home.push({ t: "queue", items: [waiting(1)] });
    await w.pass();
    expect(w.state().prompts).toEqual({});
  });
});

describe("Allow all", () => {
  const all = (...on: [number, string][]) => on.map(([id, host]) => ({ session: id, choices, choice: choices[0], host }));

  it("answers each on its own host, and says so once", async () => {
    await w.store.answerAll(all([1, ""], [2, ""], [1, "box"]));
    expect([w.home.typed(1), w.home.typed(2), w.box.typed(1), w.box.typed(2)]).toEqual([["\r"], ["\r"], ["\r"], []]);
    expect(w.toast()).toBe("Answered 3 prompts ✓");
  });

  it("of one says what an answer says", async () => {
    await w.store.answerAll(all([1, ""]));
    expect(w.toast()).toBe("Yes ✓");
  });

  it("retries the ones it missed, but only those still asking the same", async () => {
    for (const [d, ids] of [[w.home, [1]], [w.box, [1, 2, 3]]] as const) {
      d.answers.dump = { t: "text", text: "Proceed?\n❯ 1. Yes\n  2. Always\n  3. No\n" };
      d.push({ t: "queue", items: ids.map((id) => waiting(id)) });
    }
    await w.pass();
    const hello = w.box.answers.hello;
    w.box.answers.hello = new Error("gone");
    await w.store.answerAll(all([1, ""], [1, "box"], [2, "box"], [3, "box"]));
    expect(w.toast()).toBe("Answered 1 of 4; 3 didn't go through");
    const retry = w.state().toast!.action!;
    // 2 asks something newer since, 3 nothing at all.
    w.box.answers.hello = hello;
    w.box.answers.list = { t: "sessions", sessions: [session(1), session(2, "s2", 5), session(3)] };
    w.box.push({ t: "queue", items: [waiting(1), waiting(2, 5)] });
    await w.pass();
    w.home.sent = [];
    w.box.sent = [];
    retry.run();
    await w.pass(200);
    expect([w.box.typed(1), w.box.typed(2), w.box.typed(3), w.home.got("input")]).toEqual([["\r"], [], [], []]);
    w.box.push({ t: "queue", items: [] });
    await w.pass();
    retry.run();
    expect(w.toast()).toBe("Those prompts have moved on");
  });
});

describe("typing", () => {
  const modes = { bracketed_paste: true };
  const screen = (id: number) => ({ t: "screen", session: id, update: { size: { rows: 1, cols: 9 }, full: true, rows: [], cursor: null, modes, title: null } });

  it("sends a message, then Enter once it's been read", async () => {
    await w.store.open(1);
    expect(w.store.sendMessage("hi")).toBe(true);
    expect(w.home.typed(1)).toEqual(["hi"]);
    await w.pass(150);
    expect(w.home.typed(1)).toEqual(["hi", "\r"]);
  });

  it("sends files first, and nothing for an empty message", async () => {
    await w.store.open(1);
    expect([w.store.sendMessage("  "), w.store.sendTo(1, " ")]).toEqual([false, false]);
    w.store.sendMessage("look", ["/tmp/a.png"]);
    await w.pass(1_000);
    expect(w.home.typed(1).join("|")).toMatch(/^\/tmp\/a\.png\| \|look\|\r$/);
  });

  it("finishes on the session it began on, though you've left it", async () => {
    await w.store.open(1, "box");
    w.store.sendMessage("hi");
    await w.store.open(1);
    await w.pass(150);
    expect([w.box.typed(1), w.home.typed(1)]).toEqual([["hi", "\r"], []]);
  });

  it("goes to one that isn't open, on its host", async () => {
    await w.store.open(1);
    w.home.push(screen(1));
    w.paint();
    w.store.sendTo(1, "a\nb", "box");
    w.store.sendTo(1, "a\nb");
    // Only the open one is known to take a paste.
    expect([w.box.typed(1), w.home.typed(1)]).toEqual([["a\rb"], ["\x1b[200~a\nb\x1b[201~"]]);
  });

  it("sends keys and sizes to the open session only", async () => {
    w.store.sendKey("esc");
    w.store.resizeOpen({ cols: 9, rows: 9 });
    expect([w.store.sendBytes([1]), w.store.sendMessage("x")]).toEqual([false, false]);
    expect(w.home.got("input")).toEqual([]);
    await w.store.open(2, "box");
    w.store.sendKey("esc");
    expect([w.store.sendBytes([97]), w.store.sendBytes([])]).toEqual([true, false]);
    w.store.sendBytesTo(3, [98]);
    w.store.resizeOpen({ cols: 9, rows: 9 });
    expect([w.box.typed(2), w.home.typed(3)]).toEqual([["\x1b", "a"], ["b"]]);
    expect(w.box.got("resize")).toEqual([{ t: "resize", session: 2, size: { cols: 9, rows: 9 } }]);
    expect(w.home.got("resize")).toEqual([]);
  });

  it("says when there's nobody to type to", async () => {
    await w.store.open(1);
    w.home.drop();
    expect(w.store.sendMessage("hi")).toBe(false);
    expect(w.toast()).toBe("not connected; nothing was sent");
  });
});
