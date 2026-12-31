// Every plain request the store makes: to the host it's for and no other, and
// what the caller gets when the daemon answers, refuses, or isn't there.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { HOME } from "./lib/fleet";
import { start, stop, type World } from "./store.testkit";

type Store = World["store"];
interface Row {
  call: (s: Store, host: string) => unknown;
  /** What goes over the wire. */
  sends: { t: string; [k: string]: unknown };
  reply: object;
  gives?: unknown;
  /** The toast it leaves, if it says anything. */
  says?: string;
  /** What a refusal gives, for one that doesn't throw it. */
  refused?: { gives: unknown; toast?: boolean };
  /** Without a connection it does nothing, saying nothing. */
  quietWhenGone?: boolean;
  /** Any answer will do: it carries nothing the caller reads. */
  anyReply?: boolean;
  /** Only home is ever asked. */
  homeOnly?: boolean;
  /** Starts a session, which is told the page's colors. */
  starts?: boolean;
}

const size = { cols: 120, rows: 40 };
const info = { t: "session", info: { id: 12 } };
const doc = { id: 3, key: "3", title: "Plan" };
const saved = { t: "doc_saved", doc, conflict: true };
const job = { name: "backup" } as never;
const decision = { project: "/app", id: 4, updated: 9 } as never;
const lesson = { project: "/app", label: { conversation: "c", call: "x" } } as never;
const offer = { id: 5, project: "/app", item: 1 } as never;
const toasts = (gives: unknown) => ({ gives, toast: true });

const ROWS: Record<string, Row> = {
  rename: { call: (s, h) => s.rename(1, "new", h), sends: { t: "rename", session: 1, name: "new" }, reply: {}, refused: toasts(undefined), quietWhenGone: true, anyReply: true },
  kill: { call: (s, h) => s.kill(1, h), sends: { t: "kill", session: 1 }, reply: {}, refused: toasts(undefined), quietWhenGone: true, anyReply: true },
  review: { call: (s, h) => s.review(decision, { a: "retire" }, h), sends: { t: "review", project: "/app", id: 4, action: { a: "retire" }, seen: 9 }, reply: {}, gives: true, says: "Retired #4 ✓", refused: toasts(false), anyReply: true },
  servedTo: { call: (s, h) => s.servedTo(decision, h), sends: { t: "served_to", project: "/app", id: 4 }, reply: { t: "served_to", sessions: [1] }, gives: [1] },
  allDecisions: { call: (s, h) => s.allDecisions(h), sends: { t: "decisions", cwd: null }, reply: { t: "decisions", decisions: [1] }, gives: [1], refused: { gives: null } },
  decisionCards: { call: (s, h) => s.decisionCards(h), sends: { t: "decision_cards", cwd: null }, reply: { t: "decision_cards", cards: [1] }, gives: [1] },
  allLessons: { call: (s, h) => s.allLessons(h), sends: { t: "lessons", cwd: null }, reply: { t: "lessons", lessons: [1] }, gives: [1], refused: { gives: null } },
  forgetLesson: { call: (s, h) => s.forgetLesson(lesson, h), sends: { t: "forget_label", cwd: "/app", moment: "c:x" }, reply: {}, gives: true, says: "Forgot the lesson ✓", refused: toasts(false), anyReply: true },
  allDocs: { call: (s, h) => s.allDocs(h), sends: { t: "docs" }, reply: { t: "docs", docs: [doc], unread: 2, at: 7 }, gives: { docs: [doc], unread: 2, at: 7 }, refused: { gives: null } },
  sessionDocs: { call: (s, h) => s.sessionDocs(1, h), sends: { t: "docs", session: 1 }, reply: { t: "docs", docs: [doc] }, gives: [doc] },
  sessionFiles: { call: (s, h) => s.sessionFiles(1, ["a.md"], h), sends: { t: "session_files", session: 1, check: ["a.md"] }, reply: { t: "session_files", files: [1], passing: [2] }, gives: { files: [1], passing: [2] } },
  readSessionFile: { call: (s, h) => s.readSessionFile(1, "a.md", h), sends: { t: "read_session_file", session: 1, path: "a.md" }, reply: { t: "session_file_text", file: { path: "a.md" }, text: "hi" }, gives: { file: { path: "a.md" }, text: "hi" } },
  awayDigest: { call: (s) => s.awayDigest(5, "repo" as never), sends: { t: "digest", since_ms: 5, by: "repo" }, reply: { t: "digest", digest: { n: 1 } }, gives: { n: 1 }, homeOnly: true },
  supervisorLog: { call: (s) => s.supervisorLog(), sends: { t: "supervisor_log" }, reply: { t: "supervisor_log", entries: [1], on: true }, gives: { entries: [1], on: true }, homeOnly: true },
  webServerConfig: { call: (s, h) => s.webServerConfig({ on: true }, h), sends: { t: "web_server_config", on: true }, reply: { t: "web_server_state", state: { on: true } }, gives: { on: true } },
  pieceReviews: { call: (s, h) => s.pieceReviews(undefined, h), sends: { t: "piece_reviews" }, reply: { t: "text", text: "on" }, gives: true },
  "pieceReviews off": { call: (s, h) => s.pieceReviews(false, h), sends: { t: "piece_reviews", on: false }, reply: { t: "text", text: "off" }, gives: false },
  followMain: { call: (s, h) => s.followMain(undefined, h), sends: { t: "follow_main" }, reply: { t: "follow_main", state: { on: false } }, gives: { on: false } },
  "followMain on": { call: (s, h) => s.followMain(true, h), sends: { t: "follow_main", on: true }, reply: { t: "follow_main", state: { on: true } }, gives: { on: true } },
  supervisorWatch: { call: (s, h) => s.supervisorWatch(h), sends: { t: "supervisor_watch" }, reply: { t: "supervisor_watch", prs: [], polled_at: 3, next_at: null, on: true }, gives: { prs: [], polled_at: 3, next_at: undefined, on: true } },
  reviewPr: { call: (s) => s.reviewPr("u"), sends: { t: "review_pr", url: "u" }, reply: { t: "pr_review", review: { url: "u" } }, gives: { url: "u" }, homeOnly: true },
  mergePr: { call: (s) => s.mergePr("u"), sends: { t: "merge_pr", url: "u" }, reply: { t: "text", text: "merged" }, gives: "merged", homeOnly: true },
  commentPr: { call: (s) => s.commentPr("u", "split it"), sends: { t: "comment_pr", url: "u", text: "split it" }, reply: { t: "text", text: "told s1" }, gives: "told s1", homeOnly: true },
  supervisorSession: { call: (s) => s.supervisorSession(), sends: { t: "supervisor_session", cwd: "", size, env: [] }, reply: info, gives: 12, homeOnly: true, starts: true },
  pastSessions: { call: (s, h) => s.pastSessions(h), sends: { t: "history" }, reply: { t: "history", sessions: [1] }, gives: [1] },
  resume: { call: (s, h) => s.resume("7-1", "and?", h), sends: { t: "resume", key: "7-1", size, env: [], text: "and?" }, reply: info, gives: 12, starts: true },
  repoList: { call: (s, h) => s.repoList(h), sends: { t: "repos" }, reply: { t: "repos", list: { repos: [] } }, gives: { repos: [] } },
  repoEdit: { call: (s, h) => s.repoEdit({ do: "add", path: "/x" } as never, h), sends: { t: "repo_edit", edit: { do: "add", path: "/x" } }, reply: { t: "repos", list: { repos: [1] } }, gives: { repos: [1] } },
  wikiListing: { call: (s, h) => s.wikiListing("/app", h), sends: { t: "wiki", cwd: "/app" }, reply: { t: "wiki", listing: { pages: [] } }, gives: { pages: [] } },
  wikiPage: { call: (s, h) => s.wikiPage("/app", "overview", h), sends: { t: "wiki_page", cwd: "/app", page: "overview" }, reply: { t: "wiki_page", page: { slug: "overview" } }, gives: { slug: "overview" } },
  wikiExplore: { call: (s, h) => s.wikiExplore("/app", true, h), sends: { t: "wiki_explore", cwd: "/app", stale: true, agent: "claude", size, env: [] }, reply: info, gives: 12, starts: true },
  startTutor: { call: (s) => s.startTutor(), sends: { t: "tutor", agent: "claude", size, env: [] }, reply: info, gives: 12, homeOnly: true, starts: true },
  searchHistory: { call: (s) => s.searchHistory("kite", 5), sends: { t: "search", query: "kite", since_ms: 5, limit: 30 }, reply: { t: "search", results: { hits: [] } }, gives: { hits: [] }, homeOnly: true },
  openDoc: { call: (s, h) => s.openDoc("3", h), sends: { t: "open_doc", key: "3" }, reply: { t: "doc", doc }, gives: doc },
  docComments: { call: (s, h) => s.docComments("3", h), sends: { t: "doc_comments", key: "3" }, reply: { t: "doc_comments", comments: [1] }, gives: [1] },
  readAsk: { call: (s, h) => s.readAsk({ is: "item", id: 3 }, h), sends: { t: "read_ask", of: { is: "item", id: 3 } }, reply: { t: "ask", shown: { ask: 1 } }, gives: { ask: 1 } },
  answerAsk: { call: (s, h) => s.answerAsk({ is: "plan", id: 3 }, "m", false, "later", h), sends: { t: "answer_ask", of: { is: "plan", id: 3 }, mark: "m", accept: false, comment: "later" }, reply: { t: "ask_answered", note: "told" }, gives: { note: "told", changed: null } },
  approvePlan: { call: (s, h) => s.approvePlan(3, h), sends: { t: "comment_doc", key: "3", text: "lgtm" }, reply: { t: "doc_comments", comments: [], to: "s1" }, says: "Approved doc 3 · s1 hears it next", refused: toasts(undefined) },
  commentDoc: { call: (s, h) => s.commentDoc("3", "a line", "why?", h), sends: { t: "comment_doc", key: "3", text: "why?", quote: "a line" }, reply: { t: "doc_comments", comments: [1] }, gives: { comments: [1], to: undefined } },
  resolveComment: { call: (s, h) => s.resolveComment("3", 2, h), sends: { t: "resolve_comment", key: "3", comment: 2 }, reply: { t: "doc_comments", comments: [] }, gives: [] },
  saveDoc: { call: (s, h) => s.saveDoc("3", "base", "text", h), sends: { t: "save_doc", key: "3", base: "base", body: "text" }, reply: saved, gives: { doc, conflict: true } },
  docHistory: { call: (s, h) => s.docHistory("3", "v1", h), sends: { t: "doc_history", key: "3", version: "v1" }, reply: { t: "doc_history", versions: [1], text: "old" }, gives: { versions: [1], text: "old" } },
  restoreDoc: { call: (s, h) => s.restoreDoc("3", "base", "v1", h), sends: { t: "restore_doc", key: "3", base: "base", version: "v1" }, reply: saved, gives: { doc, conflict: true } },
  deleteDoc: { call: (s, h) => s.deleteDoc("3", "base", h), sends: { t: "delete_doc", key: "3", base: "base" }, reply: { t: "doc_deleted", token: "t1" }, gives: { token: "t1" } },
  "deleteDoc, saved since": { call: (s, h) => s.deleteDoc("3", "base", h), sends: { t: "delete_doc", key: "3", base: "base" }, reply: saved, gives: { conflict: doc } },
  deletedDocs: { call: (s, h) => s.deletedDocs(h), sends: { t: "deleted_docs" }, reply: { t: "deleted_docs", docs: [1] }, gives: [1], refused: { gives: [] } },
  undeleteDoc: { call: (s, h) => s.undeleteDoc("t1", h), sends: { t: "undelete_doc", token: "t1" }, reply: { t: "doc", doc }, gives: doc },
  spawn: { call: (s, h) => s.spawn(["claude"], "/app", "x", "", h), sends: { t: "spawn", spec: { command: ["claude"], cwd: "/app", name: "x", size, env: [], worktree: "" } }, reply: info, gives: 12, starts: true },
  chatSettings: { call: (s, h) => s.chatSettings(h), sends: { t: "chat_settings" }, reply: { t: "chat_settings", settings: { agent: "pi" } }, gives: { agent: "pi" } },
  setChatSettings: { call: (s, h) => s.setChatSettings({ agent: "pi" } as never, h), sends: { t: "chat_settings", set: { agent: "pi" } }, reply: { t: "chat_settings", settings: { agent: "pi" } }, gives: { agent: "pi" } },
  startChat: { call: (s, h) => s.startChat("hi", null, h), sends: { t: "start_chat", text: "hi", model: null, size, env: [] }, reply: info, gives: 12, starts: true },
  draftMove: { call: (s) => s.draftMove(1), sends: { t: "draft_move", session: 1 }, reply: { t: "move_draft", summary: "- a trip" }, gives: { summary: "- a trip", fallback: null }, homeOnly: true },
  moveChat: { call: (s) => s.moveChat(1, { cwd: "/app", agent: "claude", model: "", profile: null, summary: "x", transcript: false }), sends: { t: "move_chat", session: 1, cwd: "/app", agent: "claude", model: "", profile: null, summary: "x", transcript: false, size, env: [] }, reply: info, gives: 12, homeOnly: true, starts: true },
  addItem: { call: (s, h) => s.addItem({ title: "x" } as never, h), sends: { t: "add_item", item: { title: "x" } }, reply: { t: "item", item: { id: 8 } }, gives: 8 },
  changeItem: { call: (s, h) => s.changeItem(1, { do: "status", status: "open" }, h), sends: { t: "change_item", id: 1, change: { do: "status", status: "open" } }, reply: { t: "item", item: {}, note: "worktree gone" }, gives: true, says: "worktree gone", refused: toasts(false), quietWhenGone: true, anyReply: true },
  noteItem: { call: (s, h) => s.noteItem(1, "left", h), sends: { t: "note_item", id: 1, text: "left" }, reply: {}, gives: true, refused: toasts(false), quietWhenGone: true, anyReply: true },
  checkMerged: { call: (s, h) => s.checkMerged((id) => id !== 2, h), sends: { t: "ship_merged", dry_run: true, only: null }, reply: { t: "shipped", shipped: [{ id: 1, number: 1, branch: "fix/a", against: "main" }, { id: 2, number: 2 }], kept: [] }, gives: [1], says: "Tap again to ship #1 fix/a, merged into main (as of the last fetch)", refused: toasts([]), quietWhenGone: true, anyReply: true },
  shipMerged: { call: (s, h) => s.shipMerged([1], h), sends: { t: "ship_merged", dry_run: false, only: [1] }, reply: { t: "shipped", shipped: [{ id: 1, number: 1 }], kept: [] }, says: "Shipped #1 (as of the last fetch)", refused: toasts(undefined), quietWhenGone: true, anyReply: true },
  putJob: { call: (s, h) => s.putJob(job, true, h), sends: { t: "jobs", action: { do: "put", job, replace: true } }, reply: {}, gives: null, refused: { gives: "no" }, anyReply: true },
  jobAct: { call: (s, h) => s.jobAct({ do: "run", name: "backup" } as never, "Started", h), sends: { t: "jobs", action: { do: "run", name: "backup" } }, reply: {}, gives: true, says: "Started", refused: toasts(false), anyReply: true },
  answerJob: { call: (s, h) => s.answerJob(6, false, undefined, h), sends: { t: "jobs", action: { do: "answer", id: 6, approve: false, job: null } }, reply: {}, gives: null, refused: { gives: "no" }, anyReply: true },
  jobRuns: { call: (s, h) => s.jobRuns("backup", h), sends: { t: "jobs", action: { do: "history", name: "backup" } }, reply: { t: "job_runs", runs: [1] }, gives: [1], anyReply: true },
  freeDisk: { call: (s, h) => s.freeDisk(h), sends: { t: "free_disk" }, reply: { t: "text", text: "freed 3 GB" }, says: "freed 3 GB", refused: toasts(undefined), anyReply: true },
  answerLaunch: { call: (s, h) => s.answerLaunch(offer, false, h), sends: { t: "answer_launch", project: "/app", id: 5, launch: false }, reply: { t: "text", text: "left" }, gives: null, says: "left", refused: toasts(null), anyReply: true },
  takeStep: { call: (s, h) => s.takeStep(1, 3, "leave", h), sends: { t: "take_step", session: 1, seq: 3, action: "leave" }, reply: { t: "step_taken", said: "left it" }, gives: true, says: "left it", refused: toasts(false), quietWhenGone: true, anyReply: true },
  itemFacts: { call: (s, h) => s.itemFacts(1, h), sends: { t: "item_facts", id: 1 }, reply: { t: "item_facts", facts: { ahead: 1 } }, gives: { ahead: 1 }, anyReply: true },
  itemSteps: { call: (s, h) => s.itemSteps(1, h), sends: { t: "item_steps", id: 1 }, reply: { t: "item_steps", steps: [1], answers: [], moved: [1] }, gives: { steps: [1], answers: [], moved: [1] } },
  launchItem: { call: (s, h) => s.launchItem(1, "claude", true, "", h), sends: { t: "launch_item", id: 1, agent: "claude", worktree: true, size, env: [], model: "" }, reply: info, gives: 12, starts: true },
  refineItem: { call: (s, h) => s.refineItem(1, "claude", undefined, h), sends: { t: "refine_item", id: 1, agent: "claude", size, env: [] }, reply: info, gives: 12, starts: true },
  adoptSession: { call: (s, h) => s.adoptSession(1, h), sends: { t: "adopt_session", session: 1, title: null, kind: "feature" }, reply: { t: "item", item: { number: 9, title: "x" } }, refused: toasts(undefined), quietWhenGone: true, anyReply: true },
  closeOut: { call: (s, h) => s.closeOut(1, "close", h), sends: { t: "close_out", session: 1, act: "close" }, reply: { t: "text", text: "closed" }, gives: true, says: "Closed", refused: toasts(false), anyReply: true },
};

let w: World;
beforeEach(async () => void (w = await start()));
afterEach(stop);

const both = Object.entries(ROWS).flatMap(([name, row]) =>
  (row.homeOnly ? [HOME] : [HOME, "box"]).map((host) => ({ name, row, host, at: host || "home" })),
);
const each = Object.entries(ROWS).map(([name, row]) => ({ name, row }));
/** A call's result, or the message it threw. */
const outcome = async (call: () => unknown) => {
  try {
    return { gave: await call() };
  } catch (e) {
    return { threw: (e as Error).message };
  }
};

describe("a request", () => {
  it.each(both)("$name goes to $at alone, and its answer comes back", async ({ row, host }) => {
    const [to, other] = host === HOME ? [w.home, w.box] : [w.box, w.home];
    to.answers[row.sends.t] = row.reply;
    expect(await row.call(w.store, host)).toEqual(row.gives);
    if (row.says) expect(w.toast()).toBe(row.says);
    await w.pass();
    expect(to.got(row.sends.t)).toEqual([row.sends]);
    expect(other.got(row.sends.t)).toEqual([]);
    expect(to.got("term_colors").map((m) => m.session)).toEqual(row.starts ? [12] : []);
    expect(other.got("term_colors")).toEqual([]);
    if (row.starts) expect(to.got("list").length).toBeGreaterThan(0);
  });

  it.each(each)("$name says why when the daemon refuses", async ({ row }) => {
    w.home.answers[row.sends.t] = new Error("no");
    const got = await outcome(() => row.call(w.store, HOME));
    expect(got).toEqual(row.refused ? { gave: row.refused.gives } : { threw: "no" });
    if (row.refused?.toast) expect(w.toast()).toMatch(/\bno$/);
    else expect(w.toast()).toBeUndefined();
  });

  it.each(each.filter(({ row }) => !row.homeOnly))("$name asks nobody when its host isn't connected", async ({ name, row }) => {
    // closeOut says it worked: no card shows for a host that was never paired.
    if (name === "closeOut") return;
    const got = await outcome(() => row.call(w.store, "nas"));
    if (!row.refused) expect(got).toEqual(name === "itemFacts" ? { gave: null } : { threw: expect.stringMatching(/connected/) });
    else if (row.refused.gives === "no") expect(got).toEqual({ gave: "nas isn't connected" });
    else expect(got).toEqual({ gave: row.refused.gives });
    if (row.refused?.toast && !row.quietWhenGone) expect(w.toast()).toMatch(/connected/);
    expect([...w.home.got(row.sends.t), ...w.box.got(row.sends.t)]).toEqual([]);
  });

  it.each(each.filter(({ row }) => !row.anyReply))("$name takes no other answer for its own", async ({ row }) => {
    const got = await outcome(() => row.call(w.store, HOME));
    expect(got).toEqual(row.refused ? { gave: row.refused.gives } : { threw: "unexpected reply" });
  });

  it("needs a home connection for what only home does", async () => {
    w.store.forgetToken();
    for (const { row } of each.filter((e) => e.row.homeOnly)) {
      expect(await outcome(() => row.call(w.store, HOME))).toEqual({ threw: "not connected" });
    }
  });
});

describe("starting from this machine's places", () => {
  const places = { home: "/home/me", shell: "/bin/fish", recent: [] };
  beforeEach(() => {
    w.http["/api/places"] = { body: places };
    w.home.answers.spawn = info;
  });
  const spec = () => w.home.got("spawn").at(-1)!.spec;

  it("runs a task in a worktree of its repository, or in the home folder", async () => {
    expect(await w.store.startTask(["claude", "x"], "/app", "x")).toBe(12);
    expect(spec()).toMatchObject({ cwd: "/app", worktree: "" });
    await w.store.startTask(["claude", "x"], null, "x");
    expect(spec()).toMatchObject({ cwd: "/home/me", worktree: null });
  });

  it("starts an offered item, and gives its session", async () => {
    w.home.answers.answer_launch = info;
    expect(await w.store.answerLaunch(offer, true)).toBe(12);
    expect(w.home.got("term_colors").map((m) => m.session)).toEqual([12]);
  });

  it("runs your shell in the repository itself", async () => {
    await w.store.startShell("/app");
    expect(spec()).toMatchObject({ command: ["/bin/fish"], cwd: "/app", name: null, worktree: null });
    await w.store.startShell(null);
    expect(spec()).toMatchObject({ cwd: "/home/me" });
    expect(w.asked.filter((a) => a.path === "/api/places")).toHaveLength(1);
  });

  it("asks for them again after a failure, and not without a token", async () => {
    w.http["/api/places"] = { status: 500, body: "later" };
    await expect(w.store.startShell(null)).rejects.toThrow("later");
    w.http["/api/places"] = { body: places };
    await w.store.startShell(null);
    w.store.forgetToken();
    await expect(w.store.startShell(null)).rejects.toThrow("not signed in");
  });
});

describe("searching every host", () => {
  it("merges the hits, and says which host was left out and why", async () => {
    const hit = (key: string) => ({ t: "search", results: { total: 1, hits: [{ key, start_ms: 1 }] } });
    w.home.answers.search = hit("h");
    w.box.answers.search = hit("b");
    const found = JSON.stringify(await w.store.searchEverywhere("kite", null));
    expect(found).toContain('"key":"h"');
    expect(found).toContain('"key":"b"');
    expect(w.box.got("search")).toEqual([{ t: "search", query: "kite", since_ms: null, limit: 30 }]);
    w.box.answers.search = new Error("too old");
    expect(JSON.stringify(await w.store.searchEverywhere("kite", null))).toContain("too old");
    w.box.drop();
    w.box.sent = [];
    expect(JSON.stringify(await w.store.searchEverywhere("kite", null))).toContain("box");
    expect(w.box.got("search")).toEqual([]);
  });
});
