import { describe, expect, it } from "vitest";
import { attention, bytes, diskLine, filedLine, memoryLine, memoryTitle, memoryWhy, moveDo, moveOpens, needsBlocks, needsCount, entryLine, recordLine, sessionKind, sessionRows, waitingSessions, type Waiting } from "./attention";
import cases from "../../../crates/valkyrie-proto/tests/fixtures/needs_order.json";
import { HOME } from "./fleet";
import type { AgentState, Decision, Door, Item, JobProposal, LaunchOffer, Move, MoveKind, QueueItem, SessionInfo } from "../proto";

const q = (session: number, state: AgentState, since: number, flag = false): QueueItem =>
  ({
    session,
    name: `s${session}`,
    cwd: "/r/web",
    status: { agent: "claude", state, since_ms: since, seq: 1, summary: null },
    ...(flag ? { flag: { seq: 1, reason: "CI red" } } : {}),
  }) as unknown as QueueItem;

const decision = (id: number, created: number) =>
  ({ id, project: "/r/api", kind: "decision", status: "proposed", title: `d${id}`, created }) as unknown as Decision;
const offer = (id: number, made: number) => ({ id, project: "/r/api", item: 1, number: 1, title: "t", agent: "claude", why: "", made }) as LaunchOffer;
const item = (id: number, project: string | undefined, created: number, more: Partial<Item> = {}) =>
  ({ id, number: id, title: `i${id}`, status: "proposed", project, created, by: "claude", ...more }) as unknown as Item;

const list = (w: Partial<Waiting>) =>
  attention({ queue: [], proposals: [], launches: [], items: [], ...w });

interface Case {
  name: string;
  rows: { key: string; session?: boolean; state?: string; kind?: string; since: number; first?: number; holds?: number; far?: boolean }[];
  want: string[];
}

describe("sessionKind", () => {
  it("files a session by what it waits on", () => {
    expect(sessionKind(q(1, "needs_input", 0))).toBe("ask");
    expect(sessionKind(q(1, "needs_input", 0, true))).toBe("ask");
    expect(sessionKind(q(1, "blocked", 0))).toBe("stuck");
    expect(sessionKind(q(1, "stale", 0))).toBe("stuck");
    expect(sessionKind(q(1, "review_ready", 0, true))).toBe("stuck");
    expect(sessionKind(q(1, "review_ready", 0))).toBe("done");
    expect(sessionKind(q(1, "idle", 0))).toBe("done");
  });
});

describe("attention", () => {
  it("tags another host's waiting sessions, whose ids may be home's too (ADR-0026 §3)", () => {
    const got = list({ queue: [q(1, "needs_input", 5)], far: [{ host: "box", queue: [q(1, "needs_input", 2)], proposals: [], launches: [], items: [] }] });
    expect(got.map((a) => a.key)).toEqual(["s1@box", "s1"]);
    expect(got.map((a) => (a.kind === "ask" ? a.host : null))).toEqual(["box", ""]);
    // Alt+N and following the queue go by home's sessions alone.
    expect(waitingSessions(got)).toEqual([1]);
  });
  it("merges every kind another host has waiting, keyed and tagged by host (#524)", () => {
    const same = {
      proposals: [decision(7, 2)],
      launches: [offer(1, 1)],
      items: [item(1, "/r/api", 0)],
      moves: [mv("ship", "ship #4", { to: "item", id: 9 })],
      jobProposals: [{ id: 3, made_ms: 5000, by: "claude", job: { name: "mail" } } as unknown as JobProposal],
    };
    const got = list({ ...same, far: [{ host: "box", queue: [], ...same }] });
    // Same ids and paths on both machines: no row stands in for the other's.
    expect(new Set(got.map((a) => a.key)).size).toBe(10);
    const far = got.filter((a) => a.kind !== "disk" && a.host === "box");
    expect(far.map((a) => a.key)).toEqual(["mship:ship #4@box", "decide@box", "j3@box", "f/r/api@box", "ready@box"]);
    for (const a of far) if (a.kind === "decide" || a.kind === "ready" || a.kind === "job" || a.kind === "filed") expect(recordLine(a).where).toMatch(/(^| · )on box$/);
    for (const a of got) if (a.kind === "decide" && a.host === "") expect(recordLine(a).where).not.toMatch(/(^| )on /);
  });
  // The cases the TUI is tested on too (`needs_you_goes_by_what_it_holds_up…`).
  for (const c of cases as Case[])
    it(`orders sessions and moves: ${c.name} (#758)`, () => {
      const of = (far: boolean) => {
        const rows = c.rows.map((r, n) => ({ ...r, n })).filter((r) => !!r.far === far);
        return {
          queue: rows.filter((r) => r.session).map((r) => ({ ...q(r.n, (r.state ?? "needs_input") as AgentState, r.since), name: r.key, holds: r.holds })),
          moves: rows.filter((r) => !r.session).map((r) => ({ ...mv((r.kind ?? "ship") as MoveKind, r.key, { to: "item", id: r.n }, r.since), since_ms: r.first, holds: r.holds })),
        };
      };
      const got = list({ ...of(false), far: [{ host: "box", proposals: [], launches: [], items: [], ...of(true) }] });
      expect(got.map((a) => (a.kind === "move" ? a.move.text : "item" in a ? a.item.name : a.key))).toEqual(c.want);
    });

  it("orders sessions, Decide, Filed, Ready, oldest first within each", () => {
    const got = list({
      queue: [q(1, "review_ready", 5), q(2, "needs_input", 9), q(3, "blocked", 1), q(4, "needs_input", 3)],
      proposals: [decision(7, 2)],
      launches: [offer(1, 1)],
      items: [item(10, "/r/web", 0)],
    });
    expect(got.map((a) => a.key)).toEqual(["s3", "s4", "s1", "s2", "decide", "f/r/web", "ready"]);
  });

  it("folds decisions and offers to start into a row each per host, oldest first inside (#687)", () => {
    const got = list({
      proposals: [decision(7, 9), decision(8, 2)],
      launches: [offer(1, 4), offer(2, 3)],
      far: [{ host: "box", queue: [], proposals: [decision(7, 1)], launches: [], items: [] }],
    });
    expect(got.map((a) => ("list" in a ? [a.key, a.since, a.list.map((e) => e.key)] : a.key))).toEqual([
      ["decide@box", 1000, ["d/r/api#7@box"]],
      ["decide", 2000, ["d/r/api#8", "d/r/api#7"]],
      ["ready", 3000, ["l/r/api:2", "l/r/api:1"]],
    ]);
  });

  // The same as `the_badge_counts_everything_the_app_counts` in notify.rs, and the
  // TUI's `one_count_is_shown_the_same_everywhere`.
  it("counts what's in a batched row, and offers to start not at all (#687)", () => {
    const got = list({
      queue: [q(1, "needs_input", 0)],
      proposals: [decision(1, 0), decision(2, 0)],
      launches: [offer(1, 1)],
      items: [item(1, "/r/api", 0), item(2, "/r/api", 0), item(3, "/r/web", 0), item(4, "/r/api", 0, { filed_by: [1, 9], taken: [9] }), item(5, "/r/web", 0, { status: "open" })],
    });
    expect(needsCount(got)).toBe(6);
    expect(needsCount(list({ launches: [offer(1, 1), offer(2, 1)] }))).toBe(0);
    expect(needsCount(list({ far: [{ host: "box", queue: [], proposals: [decision(1, 0), decision(2, 0)], launches: [offer(1, 1)], items: [] }] }))).toBe(2);
  });

  it("batches agent-filed items per repository, one row each", () => {
    const got = list({
      items: [item(1, "/r/api", 5), item(2, "/r/web", 1), item(3, "/r/api", 2), item(4, undefined, 9)],
    });
    expect(got.map((a) => a.kind === "filed" && [a.project, a.items.map((i) => i.id)])).toEqual([
      ["/r/web", [2]],
      ["/r/api", [1, 3]],
      [null, [4]],
    ]);
  });

  it("leaves out items already kept, and an agent's own filed-and-taken work", () => {
    const got = list({
      items: [item(1, "/r/api", 0, { status: "open" }), item(2, "/r/api", 0, { filed_by: [1, 2], taken: [2] })],
    });
    expect(got).toEqual([]);
  });
});

const mv = (kind: MoveKind, text: string, door: Door, last_ms = 0): Move => ({ kind, text, what: "w", door, from: ["k"], last_ms });

describe("moves (#359)", () => {
  it("come after the waiting sessions and before records, the longest waiting first", () => {
    const got = list({
      queue: [q(1, "needs_input", 3)],
      moves: [mv("approve", "approve plan (doc 20)", { to: "doc", id: 20 }, 9), mv("merge", "merge PR #12", { to: "pr", url: "https://g/o/r/pull/12" }, 1)],
      proposals: [decision(7, 0)],
    });
    expect(got.map((a) => a.key)).toEqual(["s1", "mmerge:merge PR #12", "mapprove:approve plan (doc 20)", "decide"]);
    expect(waitingSessions(got)).toEqual([1]);
  });

  it("nothing waits on go under everything and count for nothing (#747)", () => {
    const ask = { ...mv("other", "is #8 what you meant?", { to: "item", id: 9 }), quiet: true };
    const got = list({ moves: [ask, mv("ship", "ship #4", { to: "item", id: 4 }, 9)], launches: [offer(1, 1)] });
    expect(got.map((a) => a.key)).toEqual(["mship:ship #4", "ready", "mother:is #8 what you meant?"]);
    expect(needsCount(got)).toBe(1);
    expect(moveOpens(ask)).toBe("Answer");
  });

  it("do in one tap what the Inbox can, and open the rest", () => {
    expect(moveDo(mv("approve", "approve plan (doc 20)", { to: "doc", id: 20 }))).toEqual({ label: "Approve", to: "approve", doc: 20 });
    expect(moveDo(mv("ship", "ship #359", { to: "item", id: 41 }))).toEqual({ label: "Ship", to: "ship", item: 41, number: 359 });
    expect(moveDo(mv("accept", "accept #360", { to: "item", id: 42 }))).toEqual({ label: "Accept", to: "accept", item: 42, number: 360 });
    // The item's number is the one the move names; none when it names none (#476).
    expect(moveDo(mv("accept", "accept the docs card", { to: "item", id: 42 }))).toMatchObject({ number: null });
    const merge = mv("merge", "merge PR #12", { to: "pr", url: "u" });
    expect(moveDo(merge)).toBeNull();
    // A merge opens the review run (#365); another PR move, the PR.
    expect(moveOpens(merge)).toBe("Review run");
    // The review run is home's PRs (#524).
    expect(moveOpens(merge, "box")).toBe("Open PR");
    expect(moveOpens(mv("other", "look at PR #12", { to: "pr", url: "u" }))).toBe("Open PR");
    // A draft intent is read before it's accepted (#731), so its row has no one tap.
    const draft = mv("approve", "accept intent for #12", { to: "item", id: 12 });
    expect(moveDo(draft)).toBeNull();
    expect(moveOpens(draft)).toBe("Read intent");
    // A bug nobody could reproduce opens the item, where what was tried is (#735).
    const lost = mv("answer", "couldn't reproduce #12", { to: "item", id: 12 });
    expect(moveDo(lost)).toBeNull();
    expect(moveOpens(lost)).toBe("Show item");
    expect(moveOpens(mv("ship", "ship #12", { to: "item", id: 12 }))).toBe("Show item");
    expect(moveDo(mv("answer", "answer: pnpm?", { to: "session", id: 3 }))).toBeNull();
  });
});

describe("a low disk", () => {
  const low = [{ path: "/srv", free: 8_240_000_000, total: 1_800_000_000_000 }];
  it("is one row, before every session", () => {
    const got = list({ queue: [q(1, "needs_input", 0)], disk: { low, since: 5 } });
    expect(got.map((a) => a.key)).toEqual(["disk", "s1"]);
    expect(waitingSessions(got)).toEqual([1]);
    expect(list({ disk: { low: [], since: 0 } })).toEqual([]);
  });
  it("is a row per host, saying which (#542)", () => {
    const far = [{ host: "box", queue: [q(1, "needs_input", 0)], proposals: [], launches: [], items: [], disk: { low, since: 3 } }];
    const got = list({ disk: { low, since: 5 }, far });
    expect(got.map((a) => a.key)).toEqual(["disk@box", "disk", "s1@box"]);
    expect(got.flatMap((a) => (a.kind === "disk" ? [[a.host, recordLine(a).where]] : []))).toEqual([
      ["box", "on box"],
      [HOME, ""],
    ]);
  });
  it("is drawn above the session cards, where j/k reach it first (#402)", () => {
    const got = list({ queue: [q(1, "needs_input", 0)], disk: { low, since: 5 } });
    const drawn = needsBlocks(got).flatMap((b) => b.list.map((a) => a.key));
    expect(drawn).toEqual(got.map((a) => a.key));
    expect(needsBlocks(got).map((b) => b.kind)).toEqual(["records", "cards"]);
  });
  it("says what's free", () => {
    expect(diskLine(low)).toBe("8.2 GB free · /srv");
    expect([bytes(1_800_000_000_000), bytes(512_000_000)]).toEqual(["1.8 TB", "512 MB"]);
  });
});

describe("an install that needs a look (#373)", () => {
  const doctor = { list: [{ title: "2 dead sockets", problem: true, fixable: true }, { title: "web runs an older build", problem: true, fixable: false }], since: 7 };
  it("is home's last row, which never counts", () => {
    const got = list({ launches: [offer(1, 1)], queue: [q(1, "needs_input", 0)], doctor });
    expect(got.map((a) => a.kind)).toEqual(["ask", "ready", "doctor"]);
    expect(needsCount(got)).toBe(1);
    expect(recordLine(got[2] as never)).toMatchObject({ name: "Install needs a look", ask: "2 dead sockets · web runs an older build" });
    expect(list({ doctor: { list: [], since: 0 } })).toEqual([]);
  });
});

describe("agents waiting for memory (#593)", () => {
  const memory = {
    available: 3_100_000_000,
    total: 32_000_000_000,
    hold: 4_000_000_000,
    reserved: 2_000_000_000,
    held: [{ what: "#12 Fix login", since_ms: 9 }, { what: "a prompt to api", session: 3, since_ms: 5 }],
  };
  it("are one row per host, after a low disk and before every session", () => {
    const far = [{ host: "box", queue: [], proposals: [], launches: [], items: [], memory }];
    const got = list({ queue: [q(1, "needs_input", 0)], disk: { low: [{ path: "/srv", free: 1, total: 2 }], since: 7 }, memory, far });
    expect(got.map((a) => a.key)).toEqual(["disk", "memory", "memory@box", "s1"]);
    expect(got[1].since).toBe(5);
    expect(list({ memory: null })).toEqual([]);
  });
  it("say why and which", () => {
    expect(memoryLine(memory)).toBe("3.1 GB free · waiting: #12 Fix login · a prompt to api");
    expect(memoryWhy(memory)).toBe("3.1 GB of memory free, 2.0 GB set aside for agents just started; agents wait under 4.0 GB.");
    expect(memoryTitle(memory)).toBe("Memory low");
  });
  it("aren't low on memory when it's only set aside for ones that just started (#724)", () => {
    const aside = { ...memory, available: 15e9, reserved: 12e9 };
    expect(memoryTitle(aside)).toBe("Starting shortly");
    expect(memoryLine(aside)).toBe("after agents that just started: #12 Fix login · a prompt to api");
    expect(memoryWhy(aside)).toBe("15.0 GB of memory is free, 12.0 GB of it set aside for agents that just started.");
  });
});

describe("filedLine", () => {
  it("says how many and where", () => {
    expect(filedLine({ project: "/r/api", items: [item(1, "/r/api", 0), item(2, "/r/api", 0)] })).toBe("2 items to accept · api");
    expect(filedLine({ project: null, items: [item(1, undefined, 0)] })).toBe("1 item to accept · no repository");
  });
});

describe("recordLine", () => {
  // #338: a decision an agent proposed and a ready item the supervisor offers
  // used to share one violet square and read alike; kinds are words (UI rule 4).
  it("says each record's kind in words of its own", () => {
    const got = list({
      proposals: [decision(7, 2)],
      launches: [offer(1, 1)],
      items: [item(10, "/r/web", 0)],
      disk: { low: [{ path: "/srv", free: 1, total: 2 }], since: 0 },
    });
    const names = got.map((a) => (a.kind === "decide" || a.kind === "ready" || a.kind === "filed" || a.kind === "disk" ? recordLine(a).name : ""));
    expect(names).toEqual(["Disk low", "1 decision to review", "1 item to accept · web", "1 ready to start"]);
  });

  it("says what a ready item is: a backlog item to start, not a decision", () => {
    const [a] = list({ launches: [{ ...offer(1, 1), title: "Fix login", number: 42, why: "next in the backlog" }] });
    if (a.kind !== "ready") throw new Error(a.kind);
    expect(recordLine(a)).toMatchObject({ name: "1 ready to start", ask: "api#42 Fix login" });
    expect(entryLine(a.list[0])).toEqual({ name: "Fix login", where: "api#42", ask: "start it? · next in the backlog" });
  });
});

describe("sessionRows", () => {
  const session = (id: number) => ({ id }) as unknown as SessionInfo;
  it("lists every session, the ones waiting on you too, so the count never drops when one asks (#387)", () => {
    const sessions = [session(3), session(1), session(2)];
    const rows = sessionRows(sessions);
    expect(rows.map(({ s, n }) => [s.id, n])).toEqual([
      [3, 1],
      [1, 2],
      [2, 3],
    ]);
  });

  it("keeps a row's Alt+digit when a session before it isn't listed (#529)", () => {
    const rows = sessionRows([session(3), session(1), session(2)], [], [{ host: "box", sessions: [session(1), session(4)], layouts: [] }], (s) => s.id !== 1);
    expect(rows.map(({ s, n, host }) => [s.id, n, host])).toEqual([
      [3, 1, ""],
      [2, 3, ""],
      [4, 0, "box"],
    ]);
  });
});
