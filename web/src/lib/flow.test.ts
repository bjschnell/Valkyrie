import { describe, expect, it } from "vitest";
import { KEPT_DOES, aheadWord, flow, flowLine, handover, handoverUnstarted, tally, type Seen } from "./flow";
import type { AgentState, Item, SessionInfo, WatchedPr } from "../proto";

const BOOT = 7;
const item = (id: number, over: Partial<Item> = {}): Item => ({
  id,
  number: id + 400,
  title: `item ${id}`,
  body: "",
  kind: "feature",
  status: "open",
  priority: "p2",
  by: "human",
  boot: BOOT,
  project: "/w/a",
  created: 0,
  updated: id,
  ...over,
});
/** Item `id` with session `s` on it since second 10. */
const on = (id: number, s: number, over: Partial<Item> = {}) => item(id, { sessions: [s], joined: [[s, 10]], ...over });
const pr = (n: number) => `https://github.com/o/r/pull/${n}`;
const session = (id: number, state: AgentState, over: Partial<SessionInfo> = {}): SessionInfo => ({
  id,
  name: `s${id}`,
  command: ["claude"],
  cwd: "/w/a",
  pid: 1,
  created_unix: 0,
  last_input_ms: 0,
  title: null,
  clients: 0,
  exited: null,
  status: { agent: "claude", state, ask: null, summary: null, since_ms: 60_000, seq: 0, seen: false, hooked: true },
  ...over,
});
const watched = (n: number, state: WatchedPr["state"], detail = ""): WatchedPr => ({ url: pr(n), project: "/w/a", state, detail, read_at: 1 });
const seen = (items: Item[], sessions: SessionInfo[] = [], over: Partial<Seen> = {}): Seen => ({
  items,
  sessions,
  boot: BOOT,
  flags: new Map(),
  prs: [],
  // Long after every session's last move.
  now: 600_000,
  ...over,
});
/** The only branch: its stage, state and line, five minutes in. */
const one = (s: Seen) => {
  const p = flow(s);
  expect(p.map((x) => x.branches.length)).toEqual([1]);
  const b = p[0].branches[0];
  return [b.stage, b.state, flowLine(b, () => "5m")];
};

// The same cases as `flow.rs`: the two must agree.
describe("flow", () => {
  const shipped = [20, 21, 22, 23, 24].map((id) => item(id, { parent: 1, status: "shipped" }));
  const items = [on(1, 9), on(2, 8, { parent: 1 }), item(3, { parent: 1 }), item(4, { parent: 1, blocked_by: [2] }), on(6, 5), ...shipped];
  const live = [session(9, "working"), session(8, "working"), session(5, "working")];

  it("draws a feature's orchestrator and a branch for each piece under way", () => {
    const [p, alone, ...rest] = flow(seen(items, live));
    expect(rest).toEqual([]);
    expect([p.kind, p.root.id, p.orchestrator?.state]).toEqual(["feature", 1, "working"]);
    expect(p.branches.map((b) => b.item.id)).toEqual([2, 24, 23, 22]);
    expect(p.finished).toBe(2);
    expect(p.unstarted.map((i) => [i.id, aheadWord(i, items)])).toEqual([
      [3, "Next"],
      [4, "After #402"],
    ]);
    expect(tally(p)).toEqual([{ state: "working", text: "1 running" }]);
    expect([alone.kind, alone.root.id]).toEqual(["single", 6]);
  });

  it("shows a resting orchestrator as waiting while its agents work, and one that's gone as off", () => {
    expect(flow(seen(items, [session(9, "idle"), live[1]]))[0].orchestrator?.state).toBe("waiting");
    expect(flow(seen(items, [live[1]]))[0].orchestrator).toBeNull();
  });

  it("shows a piece as waiting on an orchestrator at work, but what it handed over and a dialog as yours", () => {
    const led = [on(1, 9), on(2, 8, { parent: 1, pr: pr(12) }), on(3, 7, { parent: 1 }), on(4, 6, { parent: 1 })];
    const at = (root: SessionInfo, now = 600_000) => {
      const live = [root, session(8, "idle"), session(7, "idle"), session(6, "needs_input")];
      return flow(seen(led, live, { prs: [watched(12, "green")], now }))[0];
    };
    const states = (root: SessionInfo) => at(root).branches.map((b) => [b.state, b.detail]);
    const its = ["waiting", "the feature orchestrator"];
    const now = states(session(9, "working"));
    expect(now.slice(0, 2)).toEqual([its, its]);
    expect(now[2][0]).toBe("needs");
    // It checked the PR and said so. `#123` isn't `#12`.
    const said = (you: string) => states(session(9, "working", { wrap: { you: [you], at_ms: 60_000 } as SessionInfo["wrap"] }))[0][0];
    expect([said("merge PR #123"), said("merge PR #12")]).toEqual(["waiting", "needs"]);
    // One you keep is yours at once (#572).
    led[1].mine = true;
    expect(states(session(9, "working")).slice(0, 2)).toEqual([["needs", "merge PR #12"], its]);
    led[1].mine = false;
    // Its turn over, what it left is yours, and it waits for news.
    expect(states(session(9, "idle")).slice(0, 2)).toEqual([
      ["needs", "merge PR #12"],
      ["review", "its turn ended"],
    ]);
    expect(at(session(9, "idle")).orchestrator?.state).toBe("waiting");
    // Just stopped, it can still be woken for them; not at a dialog of its own.
    const soon = (state: AgentState) => at(session(9, state), 60_000 + 5 * 60_000).branches.map((b) => b.state);
    expect(soon("idle")).toEqual(["waiting", "waiting", "needs"]);
    expect(soon("needs_input")).toEqual(["needs", "review", "needs"]);
  });

  it("holds the merge of a piece until its review settles, then its orchestrator gets to it first", () => {
    const wrap = { you: ["merge PR #12"], at_ms: 60_000 } as SessionInfo["wrap"];
    const pieces = [on(1, 9), on(2, 8, { parent: 1, pr: pr(12) })];
    const lead = (over: Partial<SessionInfo> = {}) => session(9, "idle", over);
    const at = (holds: boolean, note: string, live: SessionInfo[], now = 600_000) =>
      flow(seen(pieces, live, { prs: [{ ...watched(12, "green"), review: { holds, note, since_ms: 590_000 } }], now }))[0];
    const piece = (...of: Parameters<typeof at>) => at(...of).branches.map((b) => [b.state, b.detail])[0];
    const waits = ["waiting", "review of PR #12"];
    expect(piece(true, waits[1], [lead(), session(8, "idle")])).toEqual(waits);
    expect(piece(true, waits[1], [lead(), session(8, "idle", { wrap })])).toEqual(waits);
    expect(piece(true, waits[1], [session(8, "idle", { wrap })])).toEqual(waits);
    // Its orchestrator's wrap-up too, unless another that's ready is in it.
    expect(at(true, waits[1], [lead({ wrap }), session(8, "idle")]).orchestrator?.state).toBe("waiting");
    const both = { you: ["merge PR #12, then #13"], at_ms: 60_000 } as SessionInfo["wrap"];
    expect(at(true, waits[1], [lead({ wrap: both }), session(8, "idle")]).orchestrator?.state).toBe("needs");
    const yours = ["needs", "merge PR #12 (reviewed)"];
    expect(piece(false, "reviewed", [session(8, "idle")])).toEqual(yours);
    expect(piece(false, "reviewed", [lead(), session(8, "idle")])).toEqual(["waiting", "the feature orchestrator"]);
    expect(piece(false, "reviewed", [lead(), session(8, "idle")], 600_000 + 6 * 60_000)).toEqual(yours);
  });

  it("draws only work under way", () => {
    const s = seen([item(1), item(2, { parent: 1 }), on(3, 8, { status: "proposed" }), on(4, 8, { status: "dropped" })], [session(8, "working")]);
    expect(flow(s)).toEqual([]);
  });

  it("has no orchestrator for a chain with no parent", () => {
    const second = on(2, 8, { blocked_by: [1] });
    expect(flow(seen([item(1, { pr: pr(5) }), second])).map((p) => [p.kind, p.root.id])).toEqual([["chain", 1]]);
    expect(flow(seen([item(1), second])).map((p) => p.kind)).toEqual(["single"]);
  });

  it("says working only while a turn runs", () => {
    const at = (state: AgentState) => one(seen([on(1, 8)], [session(8, state)]));
    expect(at("working")).toEqual([1, "working", "Running 5m"]);
    expect(at("stale")).toEqual([1, "stopped", "Stopped 5m ago, no output"]);
    expect(at("idle")).toEqual([1, "review", "To review"]);
    expect(at("paused")[2]).toBe("Waiting: rate limit to reset");
    expect(at("needs_input")[2]).toBe("You: answer its question");
    expect(at("blocked")[1]).toBe("blocked");
    expect(one(seen([on(1, 8)]))[2]).toBe("To review");
  });

  it("takes the live status for what it does, and the last wrap-up for its stage", () => {
    const wrap = (stage: "verifying" | "planning", at_ms = 20_000) => ({ stage, at_ms, was: true });
    const at = (over: Partial<SessionInfo>) => one(seen([on(1, 8)], [session(8, "working", over)]));
    expect(at({ wrap: wrap("verifying") })[2]).toBe("Running 5m, verifying");
    expect(at({ wrap: wrap("verifying"), report: "tests 41/50" })[2]).toBe("Running 5m, tests 41/50");
    expect(at({ wrap: wrap("planning") })[0]).toBe(0);
    expect(at({ wrap: wrap("planning", 5_000) })[0]).toBe(1);
  });

  it("says whose move a pull request is", () => {
    const it5 = on(1, 8, { pr: pr(5) });
    const at = (state: WatchedPr["state"], detail = "", agent: AgentState = "idle") =>
      one(seen([it5], [session(8, agent)], { prs: [watched(5, state, detail)] }));
    expect(at("green")).toEqual([2, "needs", "You: merge PR #5"]);
    expect(at("pending")).toEqual([2, "waiting", "Waiting: checks on PR #5"]);
    expect(at("red", "CI red on PR #5: web")).toEqual([2, "blocked", "Blocked: CI red on PR #5: web"]);
    expect(at("red", "", "working")[1]).toBe("working");
    expect(one(seen([it5], [], { prs: [watched(5, "red")] }))[1]).toBe("blocked");
    expect(one(seen([it5]))[2]).toBe("Waiting: PR #5 open");
    expect(one(seen([{ ...it5, pr_closed: true }]))).toEqual([1, "stopped", "Stopped, PR closed without merging"]);
    expect(one(seen([{ ...it5, pr_closed: true }], [session(8, "idle")]))[2]).toBe("Stopped 5m ago, PR closed without merging");
    expect(one(seen([{ ...it5, pr_merged: true }]))).toEqual([3, "done", "Merged 5m ago"]);
  });

  it("holds a merge until the pull request's checks pass, and nothing else", () => {
    const asks = (...you: string[]) => ({ wrap: { you, at_ms: 60_000 } as SessionInfo["wrap"] });
    const at = (prs: WatchedPr[], over = asks("merge PR #5"), mine = false) =>
      one(seen([on(1, 8, { pr: pr(5), mine })], [session(8, "idle", over)], { prs }))[2];
    expect(at([])).toBe("Waiting: PR #5 open");
    const running = [watched(5, "pending")];
    expect(at(running)).toBe("Waiting: checks on PR #5");
    expect(at(running, asks("merge PR #5"), true)).toBe("Waiting: checks on PR #5");
    expect(at(running, asks("merge PR #5", "decide: pnpm or npm"))).toBe("You: decide: pnpm or npm");
    expect(at([watched(5, "green")])).toBe("You: merge PR #5");
    expect(at([watched(5, "unknown")])).toBe("You: merge PR #5");
    // An orchestrator's wrap-up asks for its piece's.
    const lead = (prs: WatchedPr[]) =>
      flow(seen([on(1, 8), item(2, { parent: 1, pr: pr(5) })], [session(8, "idle", asks("merge PR #5"))], { prs }))[0].orchestrator?.state;
    expect([lead([watched(5, "green")]), lead(running), lead([])]).toEqual(["needs", "waiting", "waiting"]);
  });

  it("doesn't ask for a merge GitHub refuses: a draft, or a required review not given", () => {
    const wrap = { you: ["merge PR #5"], at_ms: 60_000 } as SessionInfo["wrap"];
    const yours = "You: merge PR #5";
    const cases: [object, string][] = [
      [{ state: "draft" }, "Waiting: PR #5 to leave draft"],
      [{ state: "waiting", required: true }, "Waiting: review of PR #5"],
      [{ state: "waiting", from: ["ann", "acme/web"], required: true }, "Waiting: review of PR #5 from ann, acme/web"],
      [{ state: "changes_requested", required: true }, "Waiting: changes requested on PR #5"],
      [{ state: "waiting", from: ["ann"] }, yours],
      [{ state: "changes_requested" }, yours],
      [{ state: "approved" }, yours],
      [{ state: "not_needed" }, yours],
    ];
    for (const [approval, want] of cases) {
      const prs = [{ ...watched(5, "green"), approval } as WatchedPr];
      for (const over of [{}, { wrap }]) expect(one(seen([on(1, 8, { pr: pr(5) })], [session(8, "idle", over)], { prs }))[2]).toBe(want);
    }
  });

  it("puts a question before the pull request, and says why it stalled", () => {
    const asked = { stage: "in_pr" as const, side: "asked_you" as const, you: ["answer: pnpm or npm?"], line: "" };
    expect(one(seen([on(1, 8, { pr: pr(5) })], [session(8, "review_ready", { work: asked })], { prs: [watched(5, "red")] }))[2]).toBe(
      "You: answer: pnpm or npm?",
    );
    const stalled = { stage: "building" as const, side: "stalled" as const, line: "stalled: commits not pushed" };
    const s = seen([on(1, 8)], [session(8, "review_ready", { work: stalled })]);
    expect(one(s)[2]).toBe("Stopped 5m ago, commits not pushed");
    expect(one({ ...s, flags: new Map([[8, "PR #5 conflicts with main"]]) })[2]).toBe("Blocked: PR #5 conflicts with main");
    // A turn running doesn't hide it; a dialog comes first.
    const flagged = (state: AgentState) => one(seen([on(1, 8)], [session(8, state)], { flags: new Map([[8, "CI red"]]) }))[1];
    expect([flagged("working"), flagged("needs_input")]).toEqual(["blocked", "needs"]);
  });

  it("doesn't let a session gone on to another item speak for this one", () => {
    const s = seen([on(1, 8, { pr: pr(5) }), on(2, 8, { joined: [[8, 50]] })], [session(8, "working")]);
    expect(flow(s).map((p) => p.branches[0].state)).toEqual(["waiting", "working"]);
  });

  it("says what an orchestrator would do with each piece", () => {
    const [p] = flow(seen(items, [live[1]]));
    expect(handover(p.branches[0])).toBe("Leaves its agent to work");
    expect(p.unstarted.map((i) => handoverUnstarted(i, items))).toEqual(["Starts an agent on it", "Starts an agent after #402"]);
    const [gone] = flow(seen([item(1), on(2, 8, { parent: 1 })]));
    expect(handover(gone.branches[0])).toBe("Reads what its agent left, then carries it on or brings it to you");
    expect(handover({ ...gone.branches[0], state: "stopped" })).toBe("Starts an agent on it again");
    const mine = item(4, { parent: 1, mine: true, blocked_by: [2] });
    expect(handover({ ...gone.branches[0], item: mine })).toBe(KEPT_DOES);
    expect(handoverUnstarted(mine, items)).toBe(KEPT_DOES);
    expect([aheadWord(mine, items), aheadWord({ ...mine, blocked_by: [] }, items)]).toEqual(["Yours, after #402", "Yours"]);
  });
});
