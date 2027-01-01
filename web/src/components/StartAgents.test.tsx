// @vitest-environment happy-dom
// Start agents: a list of tasks, a session each. What each line starts, where,
// and what stays when some can't.
import { afterEach, describe, expect, it, vi } from "vitest";
import { item } from "../store.testkit";
import { agent, closePage, fireEvent, openPage, pickWord, screen, within, type Page, type Size } from "../screen.testkit";

const API = "/home/u/repos/api";
const WEB = "/home/u/repos/web";
const repo = (path: string) => ({ path, label: path, added: false });
const task = (id: number, more: object = {}) =>
  item(id, { project: API, body: "", kind: "feature", priority: 2, blocked_by: [], sessions: [], updated: id, created: id, ...more });
const ITEMS = [task(1, { title: "Login" }), task(2, { title: "Tests", blocked_by: [1] }), task(3, { title: "", body: "Tidy css\nmore", project: WEB })];

let page: Page;
interface Setup {
  size?: Size;
  draft?: string;
  items?: object[];
  sessions?: object[];
  ready?: (p: Page) => void;
}
async function open({ size = "wide", draft = "", items = ITEMS, sessions = [], ready }: Setup = {}) {
  page = await openPage({ size });
  page.http["/api/places"] = { body: { home: "/home/u", shell: "/bin/sh", recent: [] } };
  const a = page.home.answers;
  a.repos = { t: "repos", list: { repos: [repo(API), repo(WEB)], folders: [], hidden: [] } };
  a.spawn = { t: "session", info: { id: 12 } };
  a.launch_item = { t: "session", info: { id: 40 } };
  a.list = { t: "sessions", sessions };
  ready?.(page);
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  const { setComposerDraft } = await import("./Composer");
  setComposerDraft(draft);
  const { StartAgents } = await import("./StartAgents");
  await page.show(<StartAgents />);
}
const draft = async () => (await import("./Composer")).composerDraft();
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Add a task" });
const rows = () => screen.queryAllByRole("listitem");
/** Each row's task, where it runs and on what. */
const listed = () => rows().map((r) => [r.getAttribute("aria-label"), within(r).queryAllByRole<HTMLSelectElement>("combobox").map((s) => s.value.replace(/\|$/, "")).join(" ")]);
const labels = () => rows().map((r) => r.getAttribute("aria-label"));
const go = (name: RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const spawned = () => page.home.got("spawn").map((m) => m.spec as { command: string[]; cwd: string; worktree: string | null });

afterEach(closePage);

describe("the list", () => {
  it("opens with the composer's lines, each on the repo it names", async () => {
    await open({ draft: "Fix login in api\n\n  Tidy the web page \nCall mum\napi#1" });
    expect(listed()).toEqual([
      ["1. Fix login in api", `${API} claude`],
      ["2. Tidy the web page", `${WEB} claude`],
      ["3. Call mum", " claude"],
      ["4. Login", "claude"],
    ]);
    // An item starts in its own repo.
    expect(rows()[3].textContent).toContain("api#1Loginapi");
    expect(page.text()).toContain("4 agents · 3 repos");
    expect(document.activeElement).toBe(box());
  });

  it("takes a line with Enter, a pasted list as rows, and nothing for blank", async () => {
    await open();
    expect(page.text()).toContain("nothing yet");
    expect(go(/^Start 0 agents/).disabled).toBe(true);
    await page.press("Fix login{Enter} {Enter}");
    expect(labels()).toEqual(["1. Fix login"]);
    expect(box().value).toBe("");
    await page.user.paste("one\n\ntwo");
    await page.pass();
    expect(labels()).toEqual(["1. Fix login", "2. one", "3. two"]);
    await page.press("half{Shift>}{Enter}{/Shift}");
    expect(labels()).toHaveLength(4);
  });

  it("leaves the Enter that picks an input method's word to the keyboard (#680)", async () => {
    await open();
    await page.fill(box(), "ログイン");
    pickWord(box());
    await page.pass();
    expect(labels()).toEqual([]);
    expect(box().value).toBe("ログイン");
  });

  it("changes where a line runs and on what, and drops it", async () => {
    await open({ draft: "Fix login\nTidy" });
    const [where, what] = within(rows()[0]).getAllByRole("combobox");
    await page.user.selectOptions(what, "codex");
    await page.user.selectOptions(where, WEB);
    await page.pass();
    // Another repo runs what it last ran.
    expect(listed()[0]).toEqual(["1. Fix login", `${WEB} claude`]);
    await page.user.selectOptions(within(rows()[0]).getAllByRole("combobox")[1], "codex");
    await page.click('Drop "Tidy"');
    await page.click(/^Start 1 agent$/);
    expect(spawned()).toMatchObject([{ command: ["codex", "Fix login"], cwd: WEB, worktree: "" }]);
    // The next line there starts on it too.
    expect((await import("./Composer")).rememberedRan()).toEqual({ [WEB]: { agent: "codex" } });
  });
});

describe("the backlog beside it", () => {
  const picks = () => screen.getAllByRole<HTMLInputElement>("checkbox").map((c) => c.closest("label")!.textContent);

  it("offers what's ready first, and moves a ticked one into the list", async () => {
    await open();
    expect(picks()).toEqual(["api#1Login", "web#3Tidy css", "api#2Testsafter api#1"]);
    expect(screen.getAllByRole<HTMLInputElement>("checkbox").map((c) => c.disabled)).toEqual([false, false, true]);
    await page.click(/Login/, "checkbox");
    expect(labels()).toEqual(["1. Login"]);
    expect(picks()).toEqual(["web#3Tidy css", "api#2Testsafter api#1"]);
    await page.click('Drop "Login"');
    expect(picks()).toHaveLength(3);
  });

  it("says when nothing is ready, or all of it is in the list", async () => {
    await open({ items: [] });
    expect(page.text()).toContain("Nothing ready");
    closePage();
    await open({ items: [ITEMS[0]], draft: "#1" });
    expect(page.text()).toContain("All of them are in the list");
  });

  it("is behind a button on a phone", async () => {
    await open({ size: "phone" });
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(page.text()).toContain("2 ready");
    await page.click(/^Pick from the backlog/);
    expect(picks()).toHaveLength(3);
    await page.click(/^Pick from the backlog/);
    expect(screen.queryByRole("checkbox")).toBeNull();
  });
});

describe("starting them", () => {
  it("starts a session for each, and goes home", async () => {
    await open({ draft: "Fix login in api\nCall mum\napi#1" });
    await page.click(/^Start 3 agents/);
    expect(spawned()).toMatchObject([
      { command: ["claude", "Fix login in api"], cwd: API, worktree: "" },
      { command: ["claude", "Call mum"], cwd: "/home/u", worktree: null },
    ]);
    expect(page.home.got("launch_item")).toMatchObject([{ id: 1, agent: "claude", worktree: true }]);
    expect(page.toast()).toBe("Started 3 sessions");
    expect(page.hash()).toBe("#/");
    expect(await draft()).toBe("");
  });

  it("starts each once, however often it's pressed", async () => {
    await open({ draft: "Fix login" });
    page.home.holding = true;
    await page.press("{Control>}{Enter}{Enter}{/Control}");
    expect(go(/^Starting…/).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(spawned()).toHaveLength(1);
  });

  it("keeps what couldn't start, with why, to try again", async () => {
    await open({ draft: "one\ntwo", ready: (p) => (p.home.answers.spawn = (m) => ((m.spec as { command: string[] }).command[1] === "one" ? new Error("no such agent") : { t: "session", info: { id: 12 } })) });
    await page.click(/^Start 2/);
    expect(labels()).toEqual(["1. one, couldn't start: no such agent"]);
    expect(page.text()).toContain("1 couldn't start");
    expect(page.toast()).toBe("Started 1 session");
    expect(page.hash()).toBe("");
    await page.user.selectOptions(within(rows()[0]).getAllByRole("combobox")[1], "codex");
    await page.pass();
    expect(labels()).toEqual(["1. one"]);
    await page.click(/^Start 1/);
    expect(spawned().at(-1)!.command).toEqual(["codex", "one"]);
  });

  it("leaves out an item that waits on another, or has a session", async () => {
    await open({ items: [...ITEMS, task(4, { title: "Taken", sessions: [7], boot: 1 })], sessions: [agent(7)], draft: "api#2\napi#4\nCall mum" });
    expect(labels()).toEqual(["1. Tests, after api#1", "2. Taken, has a session", "3. Call mum"]);
    await page.click(/^Start 1 agent$/);
    expect(page.home.got("launch_item")).toEqual([]);
    expect(labels()).toEqual(["1. Tests, after api#1", "2. Taken, has a session"]);
    expect(page.hash()).toBe("");
  });

  it("stays open on a line you haven't added", async () => {
    await open({ draft: "one" });
    await page.fill(box(), "half a tho");
    await page.click(/^Start 1/);
    expect(box().value).toBe("half a tho");
    expect(page.hash()).toBe("");
  });

  it("can't while the daemon is away", async () => {
    await open({ draft: "one" });
    await page.drop(page.home);
    expect(go(/^Start 1/).disabled).toBe(true);
    await page.press("{Control>}{Enter}{/Control}");
    expect(spawned()).toEqual([]);
    expect(labels()).toEqual(["1. one"]);
  });
});

describe("leaving", () => {
  it("gives the lines back to the composer", async () => {
    await open({ draft: "one\napi#1" });
    await page.fill(box(), " half ");
    await page.press("{Escape}");
    expect(await draft()).toBe("one\napi#1\nhalf");
    expect(page.hash()).toBe("#/new");
    closePage();
    await open({ size: "phone" });
    await page.click("Close");
    expect(page.hash()).toBe("#/");
  });

  it("by the backdrop or the browser's own cancel, not a click inside", async () => {
    await open();
    await page.user.click(screen.getByRole("heading", { name: "Start agents" }));
    expect(page.hash()).toBe("");
    fireEvent.click(screen.getByRole("dialog"));
    expect(page.hash()).toBe("#/new");
    location.hash = "";
    const cancel = new Event("cancel", { cancelable: true });
    fireEvent(screen.getByRole("dialog"), cancel);
    expect(cancel.defaultPrevented).toBe(true);
    expect(page.hash()).toBe("#/new");
  });
});

describe("the keys", () => {
  const at = () => document.activeElement!.getAttribute("aria-label");

  it("go up into the lines, drop one, and back to the box", async () => {
    await open({ draft: "one\ntwo\nthree" });
    await page.press("{ArrowUp}");
    expect(at()).toBe("3. three");
    await page.press("kkk");
    expect(at()).toBe("1. one");
    await page.press("jd");
    expect(labels()).toEqual(["1. one", "2. three"]);
    expect(at()).toBe("2. three");
    await page.press("j");
    expect(at()).toBe("Add a task");
    await page.press("{ArrowUp}{Escape}");
    expect(at()).toBe("Add a task");
    expect(page.hash()).toBe("");
    await page.press("{Control>}{Backspace}{/Control}");
    expect(labels()).toEqual(["1. one"]);
    await page.press("{ArrowUp}{Enter}");
    expect(spawned()).toHaveLength(1);
  });

  it("keep the arrows and Ctrl+Backspace for what you're writing", async () => {
    await open({ draft: "one" });
    await page.press("two{ArrowUp}{Control>}{Backspace}{/Control}");
    expect(at()).toBe("Add a task");
    expect(labels()).toEqual(["1. one"]);
  });

  it("go through the backlog and tick it", async () => {
    await open();
    screen.getAllByRole("checkbox")[0].focus();
    await page.press("jj");
    expect(document.activeElement!.closest("label")!.textContent).toContain("Tidy css");
    await page.press("k{Enter}");
    expect(labels()).toEqual(["1. Login"]);
    screen.getAllByRole("checkbox")[0].focus();
    await page.press("{Escape}");
    expect(at()).toBe("Add a task");
    expect(page.hash()).toBe("");
  });

  it("from blank space reach the lines, or start typing", async () => {
    await open({ draft: "one\ntwo" });
    const blank = () => screen.getByRole("dialog");
    fireEvent.keyDown(blank(), { key: "j" });
    expect(at()).toBe("1. one");
    fireEvent.keyDown(blank(), { key: "k" });
    expect(at()).toBe("2. two");
    fireEvent.keyDown(blank(), { key: "x" });
    expect(at()).toBe("Add a task");
  });

  it("are the sheet's, not the page's behind it, but for Alt", async () => {
    await open({ draft: "one" });
    const behind = vi.fn();
    window.addEventListener("keydown", behind);
    try {
      const press = async (init: object) => (fireEvent.keyDown(document.body, init), await page.pass());
      box().blur();
      await press({ key: "b" });
      expect(at()).toBe("Add a task");
      await press({ key: "Enter", ctrlKey: true });
      expect(spawned()).toHaveLength(1);
      await press({ key: "Escape" });
      expect(page.hash()).toMatch(/^#\/(new)?$/);
      await page.press("x{Enter}");
      expect(behind).not.toHaveBeenCalled();
      await press({ key: "j", altKey: true });
      expect(behind).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener("keydown", behind);
    }
  });
});

describe("dictating", () => {
  type Heard = { transcript: string }[] & { isFinal: boolean };
  class Speech {
    static last: Speech;
    onresult?: (e: object) => void;
    onerror?: (e: object) => void;
    onend?: () => void;
    private said: Heard[] = [];
    constructor() {
      Speech.last = this;
    }
    start() {}
    stop() {
      this.onend?.();
    }
    say(transcript: string, isFinal = true) {
      const at = this.said.filter((r) => r.isFinal).length;
      this.said = [...this.said.slice(0, at), Object.assign([{ transcript }], { isFinal })];
      this.onresult?.({ resultIndex: at, results: this.said });
    }
  }
  const start = async (setup: Setup = {}) => {
    vi.stubGlobal("SpeechRecognition", Speech);
    vi.stubGlobal("isSecureContext", true);
    await open(setup);
    await page.click("Dictate tasks");
  };
  const say = async (text: string, final = true) => (Speech.last.say(text, final), await page.pass());

  it("makes each phrase a line as it's heard", async () => {
    await start({ size: "phone" });
    await say("fix the", false);
    expect(box().value).toBe("fix the");
    expect(box().readOnly).toBe(true);
    await say("fix the login");
    await say("tidy up. Next call mum");
    expect(labels()).toEqual(["1. Fix the login", "2. Tidy up", "3. Call mum"]);
    await page.click("Stop dictating");
    expect(box().readOnly).toBe(false);
    expect(box().value).toBe("");
  });

  it("stops when the sheet goes", async () => {
    await start();
    const stop = vi.spyOn(Speech.last, "stop");
    await page.turn(<></>);
    expect(stop).toHaveBeenCalled();
  });

  it.each([
    ["not-allowed", "Allow the microphone to dictate"],
    ["network", "Dictation stopped: network"],
  ])("says why it stopped: %s", async (error, said) => {
    await start();
    Speech.last.onerror?.({ error });
    Speech.last.onend?.();
    await page.pass();
    expect(page.toast()).toBe(said);
    expect(screen.getByRole("button", { name: "Dictate tasks" })).toBeTruthy();
  });

  it("isn't offered where the browser can't", async () => {
    await open();
    expect(screen.queryByRole("button", { name: "Dictate tasks" })).toBeNull();
  });
});
