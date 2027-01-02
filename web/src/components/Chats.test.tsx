// @vitest-environment happy-dom
// The Chat section: its list of live and ended chats, job runs and reports on
// every host, the search, reading an ended chat, and Settings' Chat group.
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, NOON, openPage, pickWord, screen, within, type Page, type Size } from "../screen.testkit";

const DAY = 86_400_000;
const chat = (id: number, more: Parameters<typeof agent>[1] = {}) => agent(id, { kind: "chat", chat: "/t.jsonl", cwd: "/home/u/chat", ...more });
const past = (key: string, what: string, last_ms: number, more: object = {}) => ({
  key, what, last_ms, started_ms: last_ms, first_ms: last_ms, ended_ms: last_ms, chat: true, detail: "", repo: "chat", cwd: "/home/u/chat", agent: "claude", prompts: 1, ...more,
});
const report = (id: number, more: object = {}) => ({
  id, job: `job${id}`, session: 90 + id, started: 1, cwd: "/", agent: "claude", ok: true, message: "All fine", at_ms: NOON - 60_000, read: false, push: "always", place: "personal", ...more,
});
const hit = (key: string, what: string, more: object = {}) => ({
  key, what, repo: "chat", agent: "claude", field: "prompt", snippet: `…${what}…`, at_ms: NOON - 120_000, last_ms: 1, ended_ms: 5, lines: 1, chat: true, ...more,
});
const results = (...hits: object[]) => ({ t: "search", results: { query: "q", since_ms: 0, until_ms: 1, hits, total: hits.length } });
const SETTINGS = { folder: "/home/u/chat", agent: "claude", model: "sonnet", env: "inherit", idle_minutes: 60 };

let page: Page;
let Chats: typeof import("./Chats");
interface Setup {
  size?: Size;
  box?: boolean;
  sessions?: object[];
  boxSessions?: object[];
  past?: object[];
  boxPast?: object[];
  ready?: (p: Page) => void;
}

async function load({ size = "wide", box = false, sessions = [], boxSessions = [], past = [], boxPast = [], ready }: Setup = {}) {
  page = await openPage({ size, box });
  page.home.answers.list = { t: "sessions", sessions };
  page.box.answers.list = { t: "sessions", sessions: boxSessions };
  page.home.answers.history = { t: "history", sessions: past };
  page.box.answers.history = { t: "history", sessions: boxPast };
  for (const d of [page.home, page.box]) d.answers.chat_settings = { t: "chat_settings", settings: SETTINGS };
  ready?.(page);
  // The list is asked for every few seconds; every host's once here.
  await page.pass(5_000);
  Chats = await import("./Chats");
}
async function open(setup: Setup = {}, at: { open?: number | null; past?: string | null; host?: string } = {}) {
  await load(setup);
  await page.show(<Chats.ChatSection open={at.open ?? null} past={at.past ?? null} host={at.host} />);
}
const list = () => document.querySelector<HTMLElement>(".chat-list")!;
/** The list as it reads: each heading, then its rows' names. */
const listed = () => [...list().querySelectorAll(".section-title, .row-name")].map((e) => e.textContent!.trim());
const row = (name: string | RegExp) => within(list()).getByRole("button", { name });
const picked = () => list().querySelector(".row.picked .row-name")?.textContent?.trim();
const search = () => screen.getByRole<HTMLInputElement>("searchbox");

afterEach(closePage);

describe("the list", () => {
  it("holds live and ended chats by day, the newest first, and nothing else's", async () => {
    await open({
      sessions: [chat(1, { name: "Dinner" }), agent(2, { name: "work" }), chat(3, { name: "Gone", exited: 0 })],
      past: [
        past("1-1", "Trip", NOON - DAY),
        past("1-2", "Taxes", NOON - 3 * DAY, { cannot: "another account" }),
        past("1-3", "Old", NOON - 30 * DAY),
        past("1-4", "A session, not a chat", NOON, { chat: false }),
      ],
    });
    expect(listed()).toEqual(["Today", "Dinner", "Yesterday", "Trip", "This week", "Taxes", "Older", "Old"]);
    expect(row(/Taxes/).textContent).toContain("can't start again: another account");
    expect(within(list()).queryByText("home")).toBeNull();
  });

  it("opens a live chat, and an ended one to read", async () => {
    await open({ sessions: [chat(1, { name: "Dinner" })], past: [past("1-1", "Trip", NOON - DAY)] });
    await page.click(/Dinner/);
    expect(page.hash()).toBe("#/chat/1");
    await page.click(/Trip/);
    expect(page.hash()).toBe("#/chat/p/1-1");
  });

  it("marks one with a reply you haven't opened", async () => {
    await open({ sessions: [chat(1, { name: "Dinner", status: { state: "review_ready", seen: false, summary: "Try the soup" } }), chat(2)] });
    expect(row(/Dinner/).className).toContain("unread");
    expect(row(/Dinner/).textContent).toContain("Try the soup");
    expect(row(/s2/).className).not.toContain("unread");
  });

  it("says where a chat would run when there are none", async () => {
    await open();
    expect(list().textContent).toContain("No chats yet");
    expect(list().textContent).toContain("A chat runs in ~/chat on claude · sonnet. Ask anything below.");
  });

  it("heads with the job runs going, then their reports", async () => {
    const run = agent(5, { name: "job: news", unattended: { job: "news", place: "personal" }, status: { summary: "Reading" } });
    await open({ sessions: [run, chat(1, { name: "Dinner" })] });
    await page.push(page.home, { t: "reports", items: [report(1), report(2, { place: "project" })] });
    expect(listed()).toEqual(["Job runs", "news", "Reports", "job1 · done", "Today", "Dinner"]);
    await page.click(/news/);
    expect(page.hash()).toBe("#/s/5");
    await page.click(/job1/);
    expect(page.hash()).toBe("#/report/1");
  });

  it("has every connected host's, each by its name, and opens it there", async () => {
    await open({
      box: true,
      sessions: [chat(1, { name: "Dinner" })],
      boxSessions: [chat(1, { name: "Server" }), agent(6, { unattended: { job: "backup", place: "personal" } })],
      boxPast: [past("1-1", "Trip", NOON - DAY)],
    });
    expect(row(/Server/).textContent).toContain("box");
    expect(row(/Dinner/).textContent).toContain("home");
    await page.click(/Server/);
    expect(page.hash()).toBe("#/chat/1@box");
    await page.click(/Trip/);
    expect(page.hash()).toBe("#/chat/p/1-1@box");
    await page.click(/backup/);
    expect(page.hash()).toBe("#/s/6@box");
    await page.drop(page.box, 4502);
    expect(listed()).toEqual(["Today", "Dinner"]);
  });

  it("offers to pair a host whose chats are missing", async () => {
    await open({ box: true, sessions: [chat(1)] });
    await page.drop(page.box, 4411);
    await page.click(/box: not paired on this device/);
    expect(page.hash()).toBe("#/settings/connections@box");
  });
});

describe("the keys", () => {
  it("go through everything listed, and Enter opens it", async () => {
    await open({
      box: true,
      sessions: [chat(1, { name: "Dinner" }), agent(5, { unattended: { job: "news", place: "personal" } })],
      past: [past("1-1", "Trip", NOON - DAY)],
      ready: (p) => p.box.drop(4411),
    });
    await page.push(page.home, { t: "reports", items: [report(1)] });
    const opens: string[] = [];
    await page.press("{Enter}");
    expect(page.hash()).toBe("");
    for (let i = 0; i < 6; i++) {
      await page.press("j{Enter}");
      opens.push(page.hash());
    }
    expect(opens).toEqual(["#/settings/connections@box", "#/s/5", "#/report/1", "#/chat/1", "#/chat/p/1-1", "#/chat/p/1-1"]);
    await page.press("k");
    expect(picked()).toBe("Dinner");
    await page.press("{Escape}");
    expect(picked()).toBeUndefined();
  });

  it("keep the picked row when a report or a job run lands above it", async () => {
    const dinner = chat(1, { name: "Dinner" });
    const run = agent(5, { unattended: { job: "news", place: "personal" } });
    await open({ sessions: [dinner], past: [past("1-1", "Trip", NOON - DAY)] });
    await page.press("jj");
    expect(picked()).toBe("Trip");
    await page.push(page.home, { t: "reports", items: [report(1)] });
    expect(picked()).toBe("Trip");
    page.home.answers.list = { t: "sessions", sessions: [dinner, run] };
    await page.pass(5_000);
    expect(listed()).toEqual(["Job runs", "news", "Reports", "job1 · done", "Today", "Dinner", "Yesterday", "Trip"]);
    expect(picked()).toBe("Trip");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/chat/p/1-1");
    // j and k go on from where it is now.
    await page.press("k");
    expect(picked()).toBe("Dinner");
    // Up to the run, which ends: its report, under a newer one, is picked.
    await page.press("kk");
    expect(picked()).toBe("news");
    const filed = report(2, { session: 5, started: (run as { created_unix: number }).created_unix, at_ms: NOON - 30_000 });
    await page.push(page.home, { t: "reports", items: [report(3, { at_ms: NOON }), filed, report(1)] });
    expect(picked()).toBe("job2 · done");
  });

  it("keep the picked chat when it ends, and open no other while its past row isn't in", async () => {
    const [soup, dinner, stew] = [chat(3, { name: "Soup" }), chat(4, { name: "Dinner" }), chat(5, { name: "Stew" })];
    await open({ sessions: [soup, dinner, stew] });
    await page.press("jj");
    expect(picked()).toBe("Dinner");
    page.home.answers.list = { t: "sessions", sessions: [soup, stew] };
    await page.pass(5_000);
    expect(listed()).toEqual(["Today", "Soup", "Stew"]);
    expect(picked()).toBeUndefined();
    await page.press("{Enter}");
    expect(page.hash()).toBe("");
    // The next read of the past ones has it, above the rest.
    page.home.answers.history = { t: "history", sessions: [past("1-4", "Dinner", NOON, { started_ms: NOON - 600_000 })] };
    page.home.answers.list = { t: "sessions", sessions: [soup] };
    await page.pass(5_000);
    expect(listed()).toEqual(["Today", "Dinner", "Soup"]);
    expect(picked()).toBe("Dinner");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/chat/p/1-4");
  });

  it("go on from where an ended chat was", async () => {
    const [soup, dinner, stew] = [chat(3, { name: "Soup" }), chat(4, { name: "Dinner" }), chat(5, { name: "Stew" })];
    for (const [key, name] of [["j", "Stew"], ["k", "Soup"]]) {
      await open({ sessions: [soup, dinner, stew] });
      await page.press("jj");
      page.home.answers.list = { t: "sessions", sessions: [soup, stew] };
      await page.pass(5_000);
      await page.press(key);
      expect(picked()).toBe(name);
      closePage();
    }
  });

  it("start a chat with n, from an open one too", async () => {
    await open({ sessions: [chat(1)] });
    await page.press("n");
    expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "What's next" }));
    closePage();
    await open({ sessions: [chat(1)] }, { open: 1 });
    location.hash = "#/chat/1";
    await page.press("n");
    expect(page.hash()).toBe("#/chat");
  });

  it("leave an open chat with Escape, or by its New chat button", async () => {
    location.hash = "#/chat/1";
    await open({ sessions: [chat(1)] }, { open: 1 });
    location.hash = "#/chat/1";
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/chat");
    location.hash = "#/chat/1";
    await page.click(/^New chat/);
    expect(page.hash()).toBe("#/chat");
  });
});

describe("the search", () => {
  const setup: Setup = {
    sessions: [chat(1, { name: "Dinner" })],
    ready: (p) => (p.home.answers.search = results(hit("1-1", "Soup"), hit("1-2", "Stew", { session: 1, ended_ms: null, at_ms: NOON }), hit("1-3", "Code", { chat: false }))),
  };

  it("asks once you stop typing, and lists the chats that match", async () => {
    await open(setup);
    await page.press("/");
    expect(document.activeElement).toBe(search());
    await page.press("so");
    await page.pass(100);
    await page.press("up");
    await page.pass(199);
    expect(page.home.got("search")).toEqual([]);
    await page.pass(1);
    expect(page.home.got("search")).toMatchObject([{ query: "soup", limit: 300 }]);
    expect(listed()).toEqual(["2 chats", "Stew", "Soup"]);
    await page.press("{Enter}");
    expect(picked()).toBe("Stew");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/chat/1");
    await page.press("j{Enter}");
    expect(page.hash()).toBe("#/chat/p/1-1");
    await page.press("{Escape}");
    expect(search().value).toBe("");
    expect(listed()).toEqual(["Today", "Dinner"]);
  });

  it("says when nothing matches, and which hosts it didn't reach", async () => {
    await open({ box: true, ready: (p) => ((p.home.answers.search = results()), (p.box.answers.search = new Error("no index"))) });
    await page.fill(search(), "zebra");
    await page.pass(200);
    expect(page.text()).toContain("0 chats");
    expect(page.text()).toContain("No chat matches");
    expect(screen.getByRole("status").textContent).toBe("The search on box failed: no index");
  });

  it("opens a match by a click, and counts one as one", async () => {
    await open({ ready: (p) => (p.home.answers.search = results(hit("1-1", ""))) });
    await page.fill(search(), "soup");
    await page.pass(200);
    expect(listed()).toEqual(["1 chat", "Chat"]);
    // Picking an input method's word isn't leaving the box.
    pickWord(search());
    await page.pass();
    expect(document.activeElement).toBe(search());
    await page.click(/Chat ?…/);
    expect(page.hash()).toBe("#/chat/p/1-1");
  });

  it("keeps the keyboard in the search on an input method's Escape", async () => {
    await open();
    await page.fill(search(), "日本");
    pickWord(search(), "Escape");
    expect(document.activeElement).toBe(search());
  });

  it("says why it failed, but not once you've typed on", async () => {
    await open({ ready: (p) => (p.home.answers.search = new Error("no index")) });
    await page.fill(search(), "soup");
    await page.pass(200);
    expect(page.toast()).toBe("Search failed: no index");
    page.store.useApp.setState({ toast: null });
    page.home.holding = true;
    await page.fill(search(), "stew");
    await page.pass(200);
    await page.fill(search(), "");
    page.home.release();
    await page.pass();
    expect(page.toast()).toBeUndefined();
  });
});

describe("an ended chat", () => {
  const setup: Setup = { past: [past("1-1", "Trip", NOON - DAY, { idled: true, unread: true })] };
  const said = (text: string) => ({ t: "chat", session: 0, past: "1-1", reset: true, items: [{ k: "say", id: "a", text }] });
  const reply = () => screen.getByPlaceholderText<HTMLTextAreaElement>("Reply");

  it("is read without starting it, its row read at once", async () => {
    await open(setup, { past: "1-1" });
    expect(page.home.got("chat")).toEqual([{ t: "chat", session: null, past: "1-1" }]);
    expect(page.text()).toContain("Opening…");
    await page.push(page.home, said("Take the train"));
    expect(page.text()).toContain("Take the train");
    expect(page.text()).toContain("ended · idle · 1d");
    expect(row(/Trip/).className).not.toContain("unread");
    expect(row(/Trip/).getAttribute("aria-current")).toBe("true");
    expect(page.home.got("resume")).toEqual([]);
  });

  it("starts again on your reply", async () => {
    await open({ ...setup, ready: (p) => (p.home.answers.resume = { t: "session", info: { id: 8 } }) }, { past: "1-1" });
    await page.user.click(reply());
    await page.press("and{Shift>}{Enter}{/Shift}back?{Enter}");
    expect(page.home.got("resume")).toMatchObject([{ key: "1-1", text: "and\nback?" }]);
    expect(page.hash()).toBe("#/chat/8");
  });

  it("doesn't start on the Enter that picks an input method's word", async () => {
    await open(setup, { past: "1-1" });
    await page.fill(reply(), "日本");
    pickWord(reply());
    await page.pass();
    expect(page.home.got("resume")).toEqual([]);
    expect(reply().value).toBe("日本");
  });

  it("keeps the keyboard in the reply on an input method's Escape", async () => {
    await open(setup, { past: "1-1" });
    await page.fill(reply(), "日本");
    pickWord(reply(), "Escape");
    expect(document.activeElement).toBe(reply());
  });

  it("keeps your reply when it can't start", async () => {
    await open({ ...setup, ready: (p) => (p.home.answers.resume = new Error("no login")) }, { past: "1-1" });
    await page.fill(reply(), "and back?");
    await page.click("Send");
    expect(page.toast()).toBe("Couldn't start the chat again: no login");
    expect(reply().value).toBe("and back?");
    expect(reply().disabled).toBe(false);
  });

  it("takes no reply when it can't come back, and says why", async () => {
    await open({ past: [past("1-1", "Trip", NOON, { cannot: "it ran on another account" })] }, { past: "1-1" });
    expect(page.text()).toContain("Can't start it again: it ran on another account.");
    expect(screen.queryByPlaceholderText("Reply")).toBeNull();
  });

  it("says when there's no conversation to read", async () => {
    await open(setup, { past: "1-1" });
    await page.push(page.home, { t: "chat", session: 0, past: "1-1", reset: true, items: [], missing: true });
    expect(page.text()).toContain("No conversation to show.");
  });

  it("covers the list on a phone, with a way back", async () => {
    await open({ ...setup, size: "phone" }, { past: "1-1" });
    expect(document.querySelector(".chat-list")).toBeNull();
    // A phone's Enter is a new line.
    await page.user.click(reply());
    await page.press("a{Enter}b");
    expect(reply().value).toBe("a\nb");
    await page.click("Back");
    expect(page.hash()).toBe("#/chat");
  });

  it("opens live when it still runs", async () => {
    await open({ sessions: [chat(4, { name: "Trip" })], past: [past("1-1", "Trip", NOON, { session: 4, ended_ms: null })] }, { past: "1-1" });
    expect(page.hash()).toBe("#/chat/4");
  });

  // A key ends in its session's id, as the daemon names its log: session 4's is `…-4`.
  it("takes the place of the open chat that just ended", async () => {
    await open({ sessions: [chat(4)] }, { open: 4 });
    expect(page.hash()).toBe("");
    page.home.answers.list = { t: "sessions", sessions: [] };
    page.home.answers.history = { t: "history", sessions: [past("1-4", "Trip", NOON, { started_ms: NOON - 600_000 })] };
    await page.pass(5_000);
    expect(page.hash()).toBe("#/chat/p/1-4");
  });

  it("isn't what a dropped host's chat is", async () => {
    await open({ box: true, boxSessions: [chat(4)], boxPast: [past("1-4", "Trip", NOON, { started_ms: NOON - 600_000 })] }, { open: 4, host: "box" });
    await page.drop(page.box, 4502);
    expect(page.hash()).toBe("");
  });
});

describe("on a phone", () => {
  it("is the list over the composer, then the chat you open", async () => {
    await open({ size: "phone", sessions: [chat(1, { name: "Dinner" })] });
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "What's next" }).placeholder).toBe("Ask anything");
    closePage();
    await open({ size: "phone", sessions: [chat(1, { name: "Dinner" })] }, { open: 1 });
    expect(document.querySelector(".chat-list")).toBeNull();
    expect(screen.getByRole("heading").textContent).toBe("Dinner");
  });
});

describe("Settings' Chat group", () => {
  const show = async (setup: Setup = {}) => {
    await load(setup);
    await page.show(<Chats.ChatSettingsSection />);
  };
  const sets = (d = page.home) => d.got("chat_settings").filter((m) => m.set).map((m) => m.set);
  const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name);

  it("saves each field as you leave it, and only what changed", async () => {
    await show();
    await page.user.click(field("Model"));
    await page.user.tab();
    expect(sets()).toEqual([]);
    await page.fill(field("Home folder"), " /home/u/talk ");
    await page.user.tab();
    await page.fill(field("Model"), "opus");
    await page.press("{Enter}");
    await page.fill(field("Account env file"), "/home/u/.env");
    await page.press("{Enter}");
    await page.fill(field("End idle chats after (minutes)"), "0");
    await page.press("{Enter}");
    expect(sets()).toEqual([
      { ...SETTINGS, folder: "/home/u/talk" },
      { ...SETTINGS, model: "opus" },
      { ...SETTINGS, env: { file: "/home/u/.env" } },
      { ...SETTINGS, idle_minutes: 0 },
    ]);
  });

  it("doesn't save on the Enter that picks an input method's word (#793)", async () => {
    await show();
    await page.fill(field("Home folder"), "/home/u/日本");
    pickWord(field("Home folder"));
    await page.pass();
    expect(sets()).toEqual([]);
    await page.press("{Enter}");
    expect(sets()).toEqual([{ ...SETTINGS, folder: "/home/u/日本" }]);
  });

  it("changes the agent, but not to the one it is", async () => {
    await show();
    await page.click("claude", "radio");
    await page.click("codex", "radio");
    expect(sets()).toEqual([{ ...SETTINGS, agent: "codex" }]);
  });

  it("refuses an idle time that isn't one, asking nothing", async () => {
    await show();
    await page.fill(field("End idle chats after (minutes)"), "soon");
    await page.press("{Enter}");
    expect(screen.getByRole("status").textContent).toContain("a whole number of minutes, 0 for never");
    expect(sets()).toEqual([]);
  });

  it("says why the daemon refused", async () => {
    await show();
    page.home.answers.chat_settings = new Error("no such folder");
    await page.fill(field("Home folder"), "/nope");
    await page.press("{Enter}");
    expect(screen.getByRole("status").textContent).toBe("Couldn't change itno such folder");
  });

  it("picks the machine new chats start on, then shows its settings", async () => {
    await show({ box: true });
    page.home.answers.chat_host = (m) => ({ t: "hosts", hosts: ["box:7900"], chat_host: m.set });
    await page.click(/^home/, "radio");
    expect(page.home.got("chat_host")).toEqual([]);
    await page.click(/^box/, "radio");
    expect(page.home.got("chat_host")).toEqual([{ t: "chat_host", set: "box" }]);
    expect(screen.getByRole("heading", { name: "Chat on box" })).toBeTruthy();
    await page.fill(field("Model"), "haiku");
    await page.press("{Enter}");
    expect(sets(page.box)).toEqual([{ ...SETTINGS, model: "haiku" }]);
    expect(sets()).toEqual([]);

    await page.drop(page.box, 4502);
    expect(page.text()).toContain("box isn't connected");
    expect(screen.queryByLabelText("Model")).toBeNull();
    page.home.answers.chat_host = new Error("read only");
    await page.click("Chat on home instead");
    expect(screen.getByRole("status").textContent).toBe("Couldn't change it: read only");
  });
});
