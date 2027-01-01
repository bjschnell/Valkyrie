import { describe, expect, it } from "vitest";
import { headingSays, GROUPS, leads, adoptable, acceptTag, sessionWork, workLeft, workTally, agentFiled, boardStep, byGroup, firstLane, itemRef, rowState, tree, inRepo, kindCounts, kindFilter, ofKind, launchesOn, launchesShown, repoChoices, cardActions, byLane, editChange, factsLine, lane, liveSession, noteOrigin, itemNo, pieces, progress, prLink, shippedSummary, startAgent, startModel, launchModel, takenOnly, waitingOn, wouldShip, features, featureOf, featureNext, featureFinished, featureProgress, mergeAfter, featureStep, foldedItems, inPieceOrder, pieceState, pieceTally, treeRows, startFirst, chainAfter, chainLine, splitNext, type Feature } from "./backlog";
import { workState } from "./flow";
import type { AgentState, Item, LaunchOffer, SessionInfo, Stage } from "../proto";

const item = (over: Partial<Item> = {}): Item => ({
  id: 1,
  number: 1,
  title: "t",
  body: "",
  kind: "bug",
  status: "open",
  priority: "p2",
  by: "human",
  boot: 7,
  created: 0,
  updated: 0,
  ...over,
});

const session = (id: number, state: AgentState, exited: number | null = null): SessionInfo => ({
  id,
  name: `s${id}`,
  command: ["claude"],
  cwd: "/r",
  pid: 1,
  created_unix: 0,
  last_input_ms: 0,
  title: null,
  clients: 0,
  exited,
  status: { agent: "claude", state, ask: null, summary: null, since_ms: 0, seq: 0, seen: false, hooked: true },
});

describe("lane", () => {
  it("is the backlog until something is started on it", () => {
    expect(lane(item(), [], 7)).toBe("backlog");
  });

  it("is the backlog for a returned item, whose worktree is kept", () => {
    expect(lane(item({ checkout: "/r/app-wt", branch: "fix/1-x" }), [], 7)).toBe("backlog");
  });

  it("follows the newest live session's state", () => {
    const i = item({ sessions: [3, 4] });
    expect(lane(i, [session(3, "needs_input"), session(4, "working")], 7)).toBe("running");
    expect(lane(i, [session(4, "needs_input")], 7)).toBe("needs");
    expect(lane(i, [session(4, "blocked")], 7)).toBe("needs");
    expect(lane(i, [session(4, "review_ready")], 7)).toBe("review");
    // The newest one exited: the older one still running counts.
    expect(liveSession(i, [session(3, "working"), session(4, "working", 0)], 7)?.id).toBe(3);
  });

  it("keeps an interrupted session running: nothing in it is complete", () => {
    const i = item({ sessions: [4] });
    expect(lane(i, [session(4, "interrupted")], 7)).toBe("running");
    expect(lane(i, [session(4, "review_ready")], 7)).toBe("review");
    expect(lane({ ...i, pr: "https://github.com/o/r/pull/7" }, [session(4, "interrupted")], 7)).toBe("review");
  });

  it("waits on review once its sessions are gone, or belong to another daemon", () => {
    const i = item({ sessions: [3], checkout: "/r-fix-1-t" });
    expect(lane(i, [], 7)).toBe("review");
    // Session 3 of a restarted daemon is someone else's.
    expect(lane(i, [session(3, "working")], 8)).toBe("review");
    expect(liveSession(i, [session(3, "working")], 8)).toBeNull();
  });

  it("waits on review with a pull request open, unless its session needs you", () => {
    const i = item({ sessions: [4], pr: "https://github.com/o/r/pull/7" });
    expect(lane(i, [session(4, "working")], 7)).toBe("review");
    expect(lane(i, [session(4, "stale")], 7)).toBe("review");
    expect(lane(i, [session(4, "needs_input")], 7)).toBe("needs");
    expect(lane(i, [session(4, "blocked")], 7)).toBe("needs");
    expect(lane(i, [], 7)).toBe("review");
    expect(lane({ ...i, status: "shipped" }, [session(4, "working")], 7)).toBe("done");
    expect(lane({ ...i, status: "proposed" }, [], 7)).toBe("proposed");
  });

  it("follows the session of an agent's own filed work, until it's accepted", () => {
    const filed = item({ status: "proposed", by: "claude", sessions: [4], taken: [4], filed_by: [7, 4] });
    expect(agentFiled(filed)).toBe(true);
    expect(lane(filed, [session(4, "working")], 7)).toBe("running");
    expect(lane(filed, [session(4, "needs_input")], 7)).toBe("needs");
    expect(lane({ ...filed, pr: "https://github.com/o/r/pull/7" }, [session(4, "working")], 7)).toBe("review");
    expect(lane(filed, [], 7)).toBe("review");
    // Proposed without taking it, it waits on you; accepted, it's no longer agent-filed.
    expect(lane({ ...filed, filed_by: undefined }, [session(4, "working")], 7)).toBe("proposed");
    // Filed by the agent but not taken yet: a proposal like any other.
    expect(agentFiled({ ...filed, sessions: [], taken: [] })).toBe(false);
    expect(lane({ ...filed, sessions: [], taken: [] }, [], 7)).toBe("proposed");
    expect(agentFiled({ ...filed, status: "open" })).toBe(false);
    expect(lane({ ...filed, status: "shipped" }, [], 7)).toBe("done");
  });

  it("needs you when the agent stopped to ask about its plan: there's nothing to review yet (#753)", () => {
    const i = item({ sessions: [4], joined: [[4, 10]] });
    const wrapped = (stage: Stage, you: string[], at_ms = 20_000) => ({ ...session(4, "review_ready"), wrap: { stage, you, at_ms } }) as SessionInfo;
    const at = (s: SessionInfo, items = [i]) => {
      const lanes = byLane(items, [s], 7);
      return Object.entries(lanes).find(([, list]) => list.some((x) => x.id === i.id))![0];
    };
    expect(at(wrapped("planning", ["approve the plan"]))).toBe("needs");
    expect(at(wrapped("shaping", ["pick a mockup"]))).toBe("needs");
    // Asking nothing, or past the plan, what it left is there to review.
    expect(at(wrapped("planning", []))).toBe("review");
    expect(at(wrapped("building", ["look at the result"]))).toBe("review");
    // The plan of another item: one it was on before this one, or went on to after.
    expect(at(wrapped("planning", ["approve the plan"], 5_000))).toBe("review");
    const later = item({ id: 2, number: 2, sessions: [4], joined: [[4, 15]] });
    expect(at(wrapped("planning", ["approve the plan"]), [i, later])).toBe("review");
  });

  it("puts shipped and dropped items in done, whatever runs", () => {
    expect(lane(item({ status: "shipped", sessions: [3] }), [session(3, "working")], 7)).toBe("done");
    expect(lane(item({ status: "dropped" }), [], 7)).toBe("done");
  });
});

describe("takenOnly", () => {
  it("is true while only sessions that took it are live, so the user may launch over them", () => {
    const i = item({ sessions: [3, 4], taken: [4] });
    expect(takenOnly(i, [session(4, "working")], 7)).toBe(true);
    expect(takenOnly(i, [session(3, "idle"), session(4, "working")], 7)).toBe(false);
    expect(takenOnly(i, [], 7)).toBe(false);
    expect(takenOnly(i, [session(4, "working")], 8)).toBe(false);
    expect(takenOnly({ ...i, status: "proposed" }, [session(4, "working")], 7)).toBe(false);
  });
});

describe("cardActions", () => {
  it("offers Launch beside Open only while takes alone are live, with Open last, so primary (#785)", () => {
    const i = item({ project: "/r", sessions: [3, 4], taken: [4] });
    expect(cardActions(i, [session(4, "working")], 7)).toEqual(["launch", "open"]);
    expect(cardActions(i, [session(3, "idle"), session(4, "working")], 7)).toEqual(["open"]);
    expect(cardActions(i, [], 7)).toEqual(["launch"]);
    expect(cardActions({ ...i, project: undefined }, [], 7)).toEqual(["folder"]);
  });

  it("offers Accept for an agent's own filed work, also while its session runs", () => {
    const filed = item({ project: "/r", status: "proposed", sessions: [4], taken: [4], filed_by: [7, 4] });
    expect(cardActions(filed, [session(4, "working")], 7)).toEqual(["accept", "open"]);
    expect(cardActions(filed, [], 7)).toEqual(["accept"]);
  });
});

describe("byLane", () => {
  it("sorts each lane in the order to work it, and done newest first", () => {
    const lanes = byLane([item({ id: 1, updated: 5 }), item({ id: 2, updated: 9 }), item({ id: 3, status: "shipped" })], [], 7);
    expect(lanes.backlog.map((i) => i.id)).toEqual([1, 2]);
    expect(lanes.done.map((i) => i.id)).toEqual([3]);
    const done = byLane([item({ id: 4, status: "shipped", updated: 1 }), item({ id: 5, status: "dropped", updated: 9 })], [], 7);
    expect(done.done.map((i) => i.id)).toEqual([5, 4]);
  });

  it("puts ready items first, then by priority, then the oldest", () => {
    const all = [
      item({ id: 1 }),
      item({ id: 2, priority: "p0", blocked_by: [5] }), // #5 still open
      item({ id: 3, priority: "p1", blocked_by: [6] }), // #6 shipped
      item({ id: 4, priority: "p1" }),
      item({ id: 5, priority: "p3" }),
      item({ id: 6, status: "shipped" }),
      item({ id: 7, blocked_by: [99] }), // #99 deleted
    ];
    expect(byLane(all, [], 7).backlog.map((i) => i.id)).toEqual([3, 4, 1, 7, 5, 2]);
    expect(waitingOn(all[1], all)).toEqual([5]);
    // What it waits on may be in a repository the board doesn't show.
    expect(byLane([all[1], all[3]], [], 7, all).backlog.map((i) => i.id)).toEqual([4, 2]);
    expect(byLane([all[1], all[3]], [], 7).backlog.map((i) => i.id)).toEqual([2, 4]);
  });
});

describe("byGroup", () => {
  it("puts one that needs you at the top of in progress", () => {
    const working = item({ id: 1, sessions: [3], updated: 9 });
    const stuck = item({ id: 2, sessions: [4], updated: 1 });
    const { groups } = byGroup([working, stuck, item({ id: 5 })], [session(3, "working"), session(4, "needs_input")], 7);
    expect(groups.progress.map(({ item, lane }) => [item.id, lane])).toEqual([
      [2, "needs"],
      [1, "running"],
    ]);
    expect(groups.next.map(({ item }) => item.id)).toEqual([5]);
    expect(groups.review).toEqual([]);
  });

  it("puts what an agent proposed in the tray, not a group", () => {
    const { filed, groups } = byGroup([item({ id: 1, updated: 9 }), item({ id: 2, status: "proposed", by: "claude", updated: 1 })], [], 7);
    expect(filed.map((i) => i.id)).toEqual([2]);
    expect(groups.next.map(({ item }) => item.id)).toEqual([1]);
  });
});

describe("GROUPS", () => {
  it("runs the board's lanes left to right, as work flows (#266)", () => {
    expect(GROUPS.map((g) => g.title)).toEqual(["Up next", "In progress", "In review", "Done"]);
  });
});

describe("boardStep", () => {
  // Lanes of 2, 0 and 3 cards.
  const sizes = [2, 0, 3];
  it("starts on the first card", () => {
    expect(boardStep(sizes, null, "j")).toEqual([0, 0]);
    expect(boardStep([0, 0], null, "j")).toBeNull();
  });

  it("moves down a lane with j and k, rolling over empty lanes into the next", () => {
    expect(boardStep(sizes, [0, 0], "j")).toEqual([0, 1]);
    expect(boardStep(sizes, [0, 1], "j")).toEqual([2, 0]);
    expect(boardStep(sizes, [2, 2], "j")).toEqual([2, 2]);
    expect(boardStep(sizes, [2, 0], "k")).toEqual([0, 1]);
    expect(boardStep(sizes, [0, 0], "k")).toEqual([0, 0]);
  });

  it("jumps lanes with h and l, keeping the row where it can", () => {
    expect(boardStep(sizes, [0, 1], "l")).toEqual([2, 1]);
    expect(boardStep(sizes, [2, 2], "h")).toEqual([0, 1]);
    expect(boardStep(sizes, [2, 0], "l")).toEqual([2, 0]);
  });

  it("finds its feet when the lane it was in shrank", () => {
    expect(boardStep(sizes, [2, 9], "j")).toEqual([2, 2]);
    expect(boardStep([0, 4], [0, 0], "j")).toEqual([1, 0]);
  });
});

describe("firstLane", () => {
  it("opens a phone on In progress, else whatever has cards", () => {
    const g = (n: Record<string, number>) =>
      Object.fromEntries(GROUPS.map(({ group }) => [group, Array.from({ length: n[group] ?? 0 }, () => ({ item: item(), lane: "backlog" as const }))])) as never;
    expect(firstLane(g({ next: 3, progress: 1 }))).toBe("progress");
    expect(firstLane(g({ next: 3, review: 1 }))).toBe("next");
    expect(firstLane(g({ review: 1 }))).toBe("review");
    expect(firstLane(g({}))).toBe("next");
  });
});

describe("tree", () => {
  it("puts each piece under its item, one step in", () => {
    const rows = [item({ id: 3, parent: 1 }), item({ id: 1 }), item({ id: 2 }), item({ id: 4, parent: 9 })].map((i) => ({ item: i }));
    expect(tree(rows).map((r) => [r.item.id, r.depth])).toEqual([
      [1, 0],
      [3, 1],
      [2, 0],
      [4, 0],
    ]);
  });
});

describe("rowState", () => {
  it("says where an item stands in a word", () => {
    const all = [item({ id: 1, blocked_by: [2] }), item({ id: 2, number: 7 })];
    expect(rowState(all[0], "backlog", all)).toEqual({ state: "idle", word: "after #7" });
    expect(rowState(all[1], "backlog", all)).toEqual({ state: "idle", word: "ready" });
    expect(rowState(item({ pr: "https://github.com/o/r/pull/41" }), "review", all, { state: "waiting" }).word).toBe("PR #41 open");
    expect(rowState(item(), "review", all, { state: "blocked", flag: "CI red on PR #41: test" })).toEqual({ state: "blocked", word: "CI red on PR #41" });
    expect(rowState(item(), "needs", all, { state: "needs" }).state).toBe("needs_input");
  });

  // #435: a row the user still has to accept says so in every lane.
  it("marks what nobody accepted yet, wherever it stands", () => {
    const all: Item[] = [];
    const untaken = item({ status: "proposed", by: "claude" });
    // In the Features list an untaken one isn't "ready": it waits on the user.
    expect(rowState(untaken, "proposed", all)).toEqual({ state: "idle", word: "to accept" });
    expect(acceptTag(untaken, rowState(untaken, "proposed", all).word)).toBe(false);
    // An agent's own filed work keeps its lane's word, with the tag beside it.
    const own = item({ status: "proposed", by: "claude", sessions: [4], taken: [4], filed_by: [7, 4] });
    for (const state of ["working", "review", "needs"] as const) expect(acceptTag(own, rowState(own, "running", all, { state }).word)).toBe(true);
    expect(rowState(own, "running", all, { state: "working" }).word).toBe("running");
    expect(acceptTag(item(), rowState(item(), "review", all, { state: "review" }).word)).toBe(false);
  });
});

describe("itemRef", () => {
  it("names the repository when it has one", () => {
    expect(itemRef(item({ project: "/r/api", number: 2 }))).toBe("api#2");
    expect(itemRef(item({ number: 2 }))).toBe("#2");
  });
});

describe("noteOrigin", () => {
  const n = { at: 0, by: "claude", text: "x" };
  it("says where a note kept out of the brief came from", () => {
    expect(noteOrigin(n)).toBe("");
    expect(noteOrigin({ ...n, taken: true })).toBe(" · from a take");
    expect(noteOrigin({ ...n, taken: true, aside: true, from: 9 })).toBe(" · while on #9");
    expect(noteOrigin({ ...n, taken: true, aside: true })).toBe(" · from outside the item");
    // `from` is the global id; the number in its repository is what's shown.
    expect(noteOrigin({ ...n, taken: true, aside: true, from: 40, from_number: 3 })).toBe(" · while on #3");
  });
});

describe("per-repository numbers", () => {
  const items = [item({ id: 40, number: 3 }), item({ id: 41, number: 1, project: "/r/other" })];
  it("names an item by its number, and one that's gone by its id", () => {
    expect(itemNo(items, 40)).toBe(3);
    expect(itemNo(items, 41)).toBe(1);
    expect(itemNo(items, 99)).toBe(99);
  });

  it("shows numbers in what ships", () => {
    const shipped = [{ id: 40, number: 3, title: "", branch: "fix/a", against: "origin/main" }];
    expect(shippedSummary(shipped, [{ id: 41, number: 1, title: "", why: "no commits of its own" }])).toBe(
      "Shipped #3 · #1 no commits of its own (as of the last fetch)",
    );
  });
});

describe("factsLine", () => {
  it("says only what there is", () => {
    expect(factsLine({ branch: "fix/1-x", ahead: 0, commits: [], diff: "", dirty: 0 })).toBe("0 commits");
    expect(
      factsLine({ branch: "fix/1-x", ahead: 1, commits: ["abc x"], diff: "1 file changed, 2 insertions(+)", dirty: 3 }),
    ).toBe("1 commit · 1 file changed, 2 insertions(+) · 3 not committed");
  });
});

describe("editChange", () => {
  const was = item({ title: "old", body: "detail", project: "/r/a" });
  const mine = { title: "old", body: "detail", kind: "bug" as const, project: "/r/a" };

  it("sends only what was changed here", () => {
    expect(editChange(was, was, mine)).toBeNull();
    expect(editChange(was, was, { ...mine, title: "new" })).toEqual({ do: "edit", title: "new" });
    expect(editChange(was, was, { ...mine, kind: "chore", project: "/r/b" })).toEqual({
      do: "edit",
      kind: "chore",
      cwd: "/r/b",
    });
  });

  it("sends priority and what it comes after only when changed here", () => {
    expect(editChange(was, was, { ...mine, priority: "p2", blocked_by: [] })).toBeNull();
    expect(editChange(was, was, { ...mine, priority: "p0", blocked_by: [3, 2, 3] })).toEqual({
      do: "edit",
      priority: "p0",
      blocked_by: [3, 2, 3],
    });
    const now = { ...was, priority: "p1" as const };
    expect(editChange(was, now, { ...mine, priority: "p3" })).toMatchObject({ clash: expect.stringMatching(/priority/) });
    expect(editChange(was, now, { ...mine, priority: "p2" })).toBeNull();
  });

  it("sends the group only when changed here, 0 for none", () => {
    expect(editChange(was, was, { ...mine, parent: 0 })).toBeNull();
    expect(editChange(was, was, { ...mine, parent: 7 })).toEqual({ do: "edit", parent: 7 });
    const grouped = { ...was, parent: 7 };
    expect(editChange(grouped, grouped, { ...mine, parent: 0 })).toEqual({ do: "edit", parent: 0 });
    expect(editChange(was, grouped, { ...mine, parent: 8 })).toMatchObject({ clash: expect.stringMatching(/group/) });
  });

  it("keeps a change made elsewhere to a field not touched here", () => {
    const now = { ...was, body: "rewritten on the phone" };
    expect(editChange(was, now, { ...mine, title: "new" })).toEqual({ do: "edit", title: "new" });
  });

  it("refuses a field changed both here and elsewhere", () => {
    const now = { ...was, body: "rewritten on the phone" };
    const clash = editChange(was, now, { ...mine, body: "mine" });
    expect(clash).toMatchObject({ clash: expect.stringMatching(/body changed elsewhere/) });
    // Saving again, from what's there now, replaces it.
    const seen = (clash as { was: Item }).was;
    expect(editChange(seen, now, { ...mine, body: "mine" })).toEqual({ do: "edit", body: "mine" });
    // Whitespace the daemon trims away is no change, and no clash.
    expect(editChange(was, was, { ...mine, body: "detail\n" })).toBeNull();
    expect(editChange(was, now, { ...mine, body: "rewritten on the phone " })).toEqual({
      do: "edit",
      body: "rewritten on the phone ",
    });
    // The same text on both sides isn't a clash.
    expect(editChange(was, now, { ...mine, body: "rewritten on the phone" })).toEqual({
      do: "edit",
      body: "rewritten on the phone",
    });
  });

  it("after a clash, still leaves alone what changed elsewhere and not here", () => {
    const now = { ...was, title: "A2", body: "B2" };
    const first = editChange(was, now, { ...mine, body: "B3" });
    expect(first).toMatchObject({ clash: expect.stringMatching(/'s body changed/) });
    const seen = (first as { was: Item }).was;
    expect(seen.title).toBe("old");
    expect(editChange(seen, now, { ...mine, body: "B3" })).toEqual({ do: "edit", body: "B3" });
  });
});

describe("prLink", () => {
  it("links only a plain https URL", () => {
    expect(prLink("https://github.com/o/r/pull/7")).toBe("https://github.com/o/r/pull/7");
    expect(prLink(undefined)).toBeNull();
    expect(prLink("http://github.com/o/r/pull/7")).toBeNull();
    expect(prLink("javascript:alert(1)")).toBeNull();
    expect(prLink("https://")).toBeNull();
    expect(prLink("https://x/ y")).toBeNull();
  });
});

describe("shippedSummary", () => {
  it("names what shipped and counts what didn't, as of the last fetch", () => {
    const shipped = [1, 4].map((id) => ({ id, number: id, title: "", branch: `fix/${id}`, against: "origin/main" }));
    const kept = [
      { id: 2, number: 2, title: "", why: "not merged" },
      { id: 3, number: 3, title: "", why: "not merged" },
      { id: 9, number: 9, title: "", why: "branch fix/x not found" },
    ];
    expect(shippedSummary(shipped, kept)).toBe(
      "Shipped #1 #4 · 2 not merged · #9 branch fix/x not found (as of the last fetch)",
    );
    expect(shippedSummary([], [])).toBe("Nothing merged to ship (as of the last fetch)");
  });
});

describe("wouldShip", () => {
  it("names each branch, marking one a take set", () => {
    const shipped = [
      { id: 3, number: 3, title: "", branch: "fix/old", branch_taken: true, against: "origin/main" },
      { id: 4, number: 4, title: "", branch: "fix/4", against: "origin/main" },
    ];
    expect(wouldShip(shipped, [{ id: 5, number: 5, title: "", why: "not merged" }])).toBe(
      "Tap again to ship #3 fix/old (set by a take), merged into origin/main · #4 fix/4, merged into origin/main" +
        " · 1 not merged (as of the last fetch)",
    );
  });

  it("marks what an agent filed and the user hasn't accepted", () => {
    const shipped = [{ id: 6, number: 6, title: "", branch: "fix/6", branch_taken: true, filed: true, against: "origin/main" }];
    expect(wouldShip(shipped, [])).toBe(
      "Tap again to ship #6 fix/6 (agent-filed, not yet accepted), merged into origin/main (as of the last fetch)",
    );
  });
});

describe("repo filter", () => {
  const a = item({ id: 1, project: "/home/u/valkyrie" });
  const b = item({ id: 2, project: "/home/u/notes" });
  const none = item({ id: 3 });

  it("shows every item unfiltered, one repository's, or those with no folder", () => {
    expect([a, b, none].filter((i) => inRepo(i, null)).map((i) => i.id)).toEqual([1, 2, 3]);
    expect([a, b, none].filter((i) => inRepo(i, "/home/u/notes")).map((i) => i.id)).toEqual([2]);
    expect([a, b, none].filter((i) => inRepo(i, "")).map((i) => i.id)).toEqual([3]);
  });

  it("offers each repository once by name, then no folder", () => {
    expect(repoChoices([a, b, none, item({ id: 4, project: "/home/u/notes" })])).toEqual([
      { repo: "/home/u/notes", label: "notes" },
      { repo: "/home/u/valkyrie", label: "valkyrie" },
      { repo: "", label: "No folder" },
    ]);
  });

  it("names repositories that share a name by their path", () => {
    const other = item({ id: 5, project: "/work/valkyrie" });
    expect(repoChoices([a, other]).map((c) => c.label)).toEqual(["/home/u/valkyrie", "/work/valkyrie"]);
  });
});

describe("launch offer", () => {
  const offer = (project: string, model?: string): LaunchOffer => ({ id: 1, project, item: 3, number: 3, title: "t", agent: "claude", model, why: "w", made: 0 });

  it("shows the shown repository's, and what it starts on", () => {
    expect(launchesShown([offer("/a"), offer("/b")], "/b").map((o) => o.project)).toEqual(["/b"]);
    expect(launchesShown([offer("/a"), offer("/b")], null)).toHaveLength(2);
    expect(launchesOn(offer("/a"))).toBe("claude");
    expect(launchesOn(offer("/a", "opus"))).toBe("claude · opus");
  });
});

describe("startAgent", () => {
  it("starts an item on the agent it was last launched with, before this device's pick", () => {
    expect(startAgent(item({ launch: { agent: "codex", model: "gpt-5.5" } }), "claude")).toBe("codex");
    expect(startAgent(item({ launch: { agent: "claude" } }), "codex")).toBe("claude");
  });
  it("falls back to the agent last picked here, then claude", () => {
    expect(startAgent(item(), "codex")).toBe("codex");
    expect(startAgent(null, null)).toBe("claude");
    expect(startAgent(item({ launch: { agent: "aider" } }), "nonsense")).toBe("claude");
  });
  it("starts pi like the others (#428)", () => {
    expect(startAgent(item({ launch: { agent: "pi", model: "anthropic/claude-sonnet-4-5" } }), "claude")).toBe("pi");
    expect(startAgent(item(), "pi")).toBe("pi");
  });
});

describe("the launch model", () => {
  it("starts on what the item last ran with that agent, else empty", () => {
    const i = item({ launch: { agent: "claude", model: "opus" } });
    expect(startModel(i, "claude")).toBe("opus");
    expect(startModel(i, "codex")).toBe("");
    expect(startModel(item({ launch: { agent: "claude" } }), "claude")).toBe("");
    expect(startModel(null, "claude")).toBe("");
  });
  it("sends nothing for an empty field, and the agent's own for `default`", () => {
    expect(launchModel("")).toBeUndefined();
    expect(launchModel("  ")).toBeUndefined();
    expect(launchModel("Default")).toBe("");
    expect(launchModel(" sonnet ")).toBe("sonnet");
  });
});

describe("the kind filter", () => {
  const items = [
    item({ id: 1, kind: "bug" }),
    item({ id: 2, kind: "feature" }),
    item({ id: 3, kind: "bug", status: "proposed" }),
    item({ id: 4, kind: "chore", status: "shipped" }),
  ];

  it("shows every kind, or only the one picked", () => {
    expect(items.filter((i) => ofKind(i, null)).map((i) => i.id)).toEqual([1, 2, 3, 4]);
    expect(items.filter((i) => ofKind(i, "bug")).map((i) => i.id)).toEqual([1, 3]);
    expect(items.filter((i) => ofKind(i, "chore")).map((i) => i.id)).toEqual([4]);
  });

  it("keeps only a known kind between visits", () => {
    expect(kindFilter("feature")).toBe("feature");
    expect(kindFilter(null)).toBeNull();
    expect(kindFilter("epic")).toBeNull();
  });

  it("counts what's still to do of each kind", () => {
    expect(kindCounts(items)).toEqual({ bug: 2, feature: 1, chore: 0, spike: 0, debt: 0 });
  });
});

describe("groups", () => {
  const all = [
    item({ id: 1, number: 1 }),
    item({ id: 2, number: 2, parent: 1, status: "shipped" }),
    item({ id: 3, number: 3, parent: 1 }),
    item({ id: 4, number: 4, parent: 1, status: "dropped" }),
    item({ id: 5, number: 5 }),
  ];

  it("finds a parent's pieces and counts the closed ones", () => {
    expect(pieces(all[0], all).map((i) => i.id)).toEqual([2, 3, 4]);
    expect(progress(all[0], all)).toEqual([2, 3]);
    expect(progress(all[4], all)).toEqual([0, 0]);
  });
});

describe("a session's work (#346)", () => {
  const ids = (w: ReturnType<typeof sessionWork>) => w.rows.map((r) => [r.role, r.item.id]);

  it("is its item's pieces, what it waits on, then what it filed, what's left first", () => {
    const items = [
      item({ id: 46, number: 346, sessions: [5], blocked_by: [10] }),
      item({ id: 24, status: "shipped", parent: 46 }),
      item({ id: 25, parent: 46 }),
      item({ id: 10 }),
      item({ id: 65, status: "proposed", filed_by: [7, 5] }),
      // The same session number on an older daemon is another session.
      item({ id: 66, status: "proposed", filed_by: [6, 5] }),
      // A piece it also filed shows once, as required.
      item({ id: 26, parent: 46, filed_by: [7, 5] }),
    ];
    const w = sessionWork(items, 7, 5);
    expect(w.item?.id).toBe(46);
    expect(w.parent).toBeNull();
    expect(ids(w)).toEqual([
      ["required", 25],
      ["required", 26],
      ["required", 10],
      ["related", 65],
      ["required", 24],
    ]);
    // What it filed is listed, but doesn't hold its chain open (#362).
    expect([workLeft(w), workTally(w)]).toEqual([3, "3 left"]);
  });

  it("counts its parent's other pieces as its chain", () => {
    const items = [
      item({ id: 1 }),
      item({ id: 2, status: "shipped", sessions: [5], parent: 1 }),
      item({ id: 3, parent: 1 }),
      item({ id: 4, parent: 1, blocked_by: [3] }),
    ];
    const w = sessionWork(items, 7, 5);
    expect(ids(w)).toEqual([
      ["required", 3],
      ["required", 4],
    ]);
    expect(workTally(w)).toBe("2 left");
  });

  it("is on the item it joined last, and names that one's parent", () => {
    const items = [
      item({ id: 1, sessions: [5], joined: [[5, 100]] }),
      item({ id: 2, number: 302, sessions: [5], joined: [[5, 200]], parent: 9 }),
      item({ id: 9 }),
    ];
    const w = sessionWork(items, 7, 5);
    expect([w.item?.id, w.parent?.id, w.rows.length]).toEqual([2, 9, 0]);
    expect(workTally(w)).toBe("only #302 left");
    const other = sessionWork(items, 8, 5);
    expect([other.item, other.rows]).toEqual([null, []]);
  });

  it("reads all clear when the chain is done", () => {
    const w = sessionWork([item({ id: 1, status: "shipped", sessions: [5] }), item({ id: 2, status: "dropped", parent: 1 })], 7, 5);
    expect(workTally(w)).toBe("all clear");
    // An ad-hoc session that only filed: its finds are the work.
    const filed = sessionWork([item({ id: 3, filed_by: [7, 6] })], 7, 6);
    expect([filed.item, ids(filed), workTally(filed)]).toEqual([null, [["related", 3]], "1 left"]);
  });

  it("words a row's state as the TUI does", () => {
    const sessions = [session(2, "working"), session(3, "idle")];
    expect(workState(item({ sessions: [2] }), [], sessions, 7, new Map())).toEqual({ state: "working", word: "running" });
    expect(workState(item({ sessions: [3], pr: "https://x/pull/4" }), [], sessions, 7, new Map()).word).toBe("PR #4 open");
    expect(workState(item({ status: "shipped" }), [], sessions, 7, new Map())).toEqual({ state: "exited", word: "shipped" });
    expect(workState(item({}), [], sessions, 7, new Map()).word).toBe("ready");
    expect(workState(item({ status: "proposed", filed_by: [7, 1] }), [], sessions, 7, new Map()).word).toBe("to accept");
  });
});

describe("features", () => {
  // As valkyrie_proto's tests have them: the two must agree.
  const p = (id: number, after: number[] = [], status: Item["status"] = "open", over: Partial<Item> = {}) =>
    item({ id, number: id + 400, project: "a", blocked_by: after, status, ...over });
  const shape = (f: Feature) => f.nodes.map((n) => [n.depth, n.item.id]);

  it("is a tree of pieces and what waits on them, one place each", () => {
    const items = [
      p(1, [], "shipped"),
      p(2, [1], "shipped"),
      p(3, [2]),
      p(4, [1]),
      p(5, [3, 7]),
      p(6),
      p(7, [6]),
      p(8),
      p(9, [1], "open", { project: "b" }),
      p(20, [], "open", { parent: 1 }),
    ];
    const all = features(items);
    expect(all.map(shape)).toEqual([
      [[0, 1], [1, 2], [2, 3], [3, 5], [1, 4], [1, 20]],
      [[0, 6], [1, 7]],
    ]);
    // #1 was split (#20 is a piece of it), so it isn't counted as one.
    expect(featureProgress(all[0])).toEqual([1, 5]);
    // A chain with no parent counts every item, its first too.
    expect(featureProgress(all[1])).toEqual([0, 2]);
    expect(featureOf(items, 7)?.root.id).toBe(6);
    expect(featureOf(items, 8)).toBeNull();
    expect(featureOf(items, 9)).toBeNull();
  });

  it("knows what starts a waiting item's chain", () => {
    const items = [
      p(1, [], "shipped"),
      p(2, [1]),
      p(3, [2]),
      p(4, [3]),
      p(5, [], "open", { project: "b" }),
      p(6, [4, 5]),
      p(10),
      p(11, [], "open", { parent: 10 }),
      p(12, [11], "open", { parent: 10 }),
      p(13, [10]),
      p(20, [21]),
      p(21, [20]),
    ];
    const at = (id: number) => items.find((i) => i.id === id)!;
    const first = (id: number) => startFirst(at(id), items).map((i) => i.id);
    expect(first(2)).toEqual([]);
    expect(first(3)).toEqual([2]);
    expect(first(4)).toEqual([2]);
    expect(first(6)).toEqual([2, 5]);
    expect(first(13)).toEqual([11]);
    expect(first(20)).toEqual([]);
    const after = (id: number) => chainAfter(at(id), items).map((i) => i.id);
    expect(after(2)).toEqual([3, 4, 6]);
    expect(after(6)).toEqual([]);
    expect(after(20)).toEqual([21]);
  });

  it("says what to start first on a row, and never one already under way", () => {
    const chain = (first: Partial<Item>) => [p(2, [], "open", { title: "Cart", ...first }), p(3, [2]), p(4, [3])];
    const says = (items: Item[], id: number, state: AgentState = "working") => {
      const at = items.find((i) => i.id === id)!;
      return chainLine(at, lane(at, [session(9, state)], 7), items, [session(9, state)], 7);
    };
    expect(says(chain({}), 4)).toBe("Start #402 first: Cart");
    expect(says(chain({}), 2)).toBe("First of 3, before #403, #404");
    expect(says(chain({ sessions: [9] }), 4)).toBe("#402 is running: Cart");
    expect(says(chain({ sessions: [9] }), 4, "needs_input")).toBe("#402 needs you: Cart");
    expect(says(chain({ pr: "https://github.com/o/r/pull/1" }), 4)).toBe("#402 is in review: Cart");
    expect(says(chain({ status: "proposed" }), 4)).toBe("Accept #402 first: Cart");
    // One of two is running: the other is what to start.
    const two = [p(2, [], "open", { sessions: [9] }), p(5, [], "open", { project: "/r/web", title: "Api" }), p(6, [2, 5])];
    expect(says(two, 6)).toBe("Start web#405 first: Api");
    // Started before its turn: it still says so.
    const early = [p(2), p(3, [2], "open", { sessions: [9] })];
    expect(says(early, 3)).toBe("Meant to come after #402");
    expect(says([p(8)], 8)).toBeNull();
    const rows = chain({}).map((item) => ({ item }));
    expect(splitNext(rows, chain({})).ready.map((r) => r.item.id)).toEqual([2]);
    expect(splitNext(rows, chain({})).waiting.map((r) => r.item.id)).toEqual([3, 4]);
  });

  it("names its next item, and finished ones go last", () => {
    const items = [
      p(1, [], "shipped"),
      p(2, [1]),
      p(3, [1], "open", { sessions: [4] }),
      p(4, [3]),
      p(5, [1], "open", { priority: "p0" }),
      p(10, [], "shipped"),
      p(11, [10], "dropped"),
    ];
    const all = features(items);
    expect(all.map((f) => f.root.id)).toEqual([1, 10]);
    expect(featureNext(all[0], items)?.id).toBe(5);
    expect(featureFinished(all[1])).toBe(true);
    expect(featureNext(all[1], items)).toBeNull();
    // A piece before the item it's a piece of, whatever their priorities.
    const led = [p(20, [], "open", { priority: "p0" }), p(21, [], "open", { priority: "p3", parent: 20 })];
    expect(featureNext(features(led)[0], led)?.id).toBe(21);
    led[1] = { ...led[1], sessions: [4] };
    expect(featureNext(features(led)[0], led)?.id).toBe(20);
  });

  it("keeps a loop of waits as one feature, each item once", () => {
    const all = features([p(1, [2]), p(2, [1]), p(3, [3])]);
    expect(all.map((f) => featureProgress(f))).toEqual([[0, 2]]);
  });

  it("folds its finished items and draws the rest as a tree", () => {
    // 2 has 3 open under it, so it stays; 5 folds with what's under it.
    const items = [p(1), p(2, [1], "shipped"), p(3, [2]), p(4, [3]), p(5, [1], "shipped"), p(6, [5], "dropped"), p(7, [1])];
    const [f] = features(items);
    const rows = (open: boolean, deepest?: number) => treeRows(f, open, deepest).map((r) => [r.item.id, r.depth, r.rails, r.last]);
    expect(foldedItems(f).map((i) => i.id)).toEqual([5, 6]);
    expect(rows(false)).toEqual([
      [2, 1, [], false],
      [3, 2, [true], true],
      [4, 3, [true, false], true],
      [7, 1, [], true],
    ]);
    expect(rows(true).slice(3)).toEqual([
      [5, 1, [], false],
      [6, 2, [true], true],
      [7, 1, [], true],
    ]);
    // Too deep to draw: beside what it hangs under.
    expect(rows(false, 2).slice(1, 3)).toEqual([
      [3, 2, [true], false],
      [4, 2, [true], true],
    ]);
  });

  it("says where each piece stands, and counts the ones worth a look", () => {
    const items = [p(1), p(2, [1])];
    expect(pieceState(items[0], "backlog", items, true)).toEqual({ state: "next", word: "next up" });
    expect(pieceState(items[1], "backlog", items, false)).toEqual({ state: "open", word: "after #401" });
    expect(pieceState(items[1], "running", items, false, { state: "blocked", flag: "CI red on PR #4: test" })).toEqual({ state: "blocked", word: "CI red on PR #4" });
    expect(pieceState(p(3, [], "shipped"), "done", items, false)).toEqual({ state: "done", word: "shipped" });
    expect(inPieceOrder(["open", "needs", "done", "next", "working"])).toEqual(["done", "needs", "working", "next", "open"]);
    expect(pieceTally(["needs", "done", "needs", "stopped", "review", "open"]).map((t) => t.text)).toEqual(["2 need you", "1 stopped", "1 in review"]);
  });

  it("moves in the list or the tree, and between them with h and l", () => {
    const size: [number, number] = [3, 4];
    expect(featureStep(size, 1, null, "j")).toEqual([1, 0]);
    expect(featureStep(size, 1, [1, 3], "j")).toEqual([1, 3]);
    expect(featureStep(size, 1, [1, 0], "k")).toEqual([1, 0]);
    expect(featureStep(size, 1, [1, 2], "h")).toEqual([0, 1]);
    expect(featureStep(size, 1, [0, 1], "j")).toEqual([0, 2]);
    expect(featureStep(size, 2, [0, 2], "j")).toEqual([0, 2]);
    expect(featureStep(size, 1, [0, 1], "l")).toEqual([1, 0]);
    expect(featureStep([0, 0], 0, null, "j")).toBeNull();
  });

  it("merges a PR after the open PRs of what it waits on", () => {
    const pr = (i: Item) => ({ ...i, pr: `https://github.com/o/r/pull/${i.id}` });
    const items = [pr(p(1)), pr(p(2, [], "shipped")), pr(p(3, [], "open", { pr_merged: true })), p(4), pr(p(5, [1, 2, 3, 4])), p(6, [1])];
    expect(mergeAfter(items[4], items).map((i) => i.id)).toEqual([1]);
    expect(mergeAfter(items[5], items)).toEqual([]);
  });
});

describe("adoptable", () => {
  const as = (agent: string, over: Partial<SessionInfo> = {}): SessionInfo => {
    const s = { ...session(3, "idle"), ...over };
    return { ...s, status: { ...s.status, agent } };
  };

  it("takes a live session of any hooked agent", () => {
    for (const agent of ["claude", "codex", "pi", "copilot"]) expect(adoptable(as(agent), [], 7), agent).toBe(true);
  });

  it("refuses a shell, an exited session, and one already on an item", () => {
    expect(adoptable(as("generic"), [], 7)).toBe(false);
    expect(adoptable(as("pi", { exited: 0 }), [], 7)).toBe(false);
    expect(adoptable(as("pi"), [item({ sessions: [3] })], 7)).toBe(false);
    expect(adoptable(as("pi"), [item({ sessions: [3], status: "proposed" })], 7)).toBe(false);
  });

  it("ignores a shipped item, and one whose session ids are from another boot", () => {
    expect(adoptable(as("pi"), [item({ sessions: [3], status: "shipped" })], 7)).toBe(true);
    expect(adoptable(as("pi"), [item({ sessions: [3], boot: 6 })], 7)).toBe(true);
  });
});

describe("leads", () => {
  it("is an unfinished feature with a piece still open", () => {
    const root = item({ id: 1 });
    const piece = item({ id: 2, parent: 1 });
    expect(leads(root, [root, piece])).toBe(true);
    expect(leads(piece, [root, piece])).toBe(false);
    expect(leads(root, [root, { ...piece, status: "shipped" }])).toBe(false);
    expect(leads({ ...root, status: "dropped" }, [root, piece])).toBe(false);
  });
});

it("leaves a card's state to its lane's heading when both say the same (#724)", () => {
  expect(headingSays("backlog", "ready")).toBe(true);
  expect(headingSays("review", "to review")).toBe(true);
  expect(headingSays("backlog", "after #3")).toBe(false);
  expect(headingSays("review", "merged")).toBe(false);
});
