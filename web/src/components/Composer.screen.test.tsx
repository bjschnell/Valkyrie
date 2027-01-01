// @vitest-environment happy-dom
// The home composer (#275): what a line, a `#`, several lines or nothing does,
// and what each daemon is asked. Composer.test.ts has the plain shell's requests.
import { afterEach, describe, expect, it } from "vitest";
import { item } from "../store.testkit";
import { agent, closePage, fireEvent, openPage, screen, within, type Page, type Size } from "../screen.testkit";

const API = "/home/u/repos/api";
const WEB = "/home/u/repos/web";
const repo = (path: string) => ({ path, label: path, added: false });
const task = (id: number, more: object = {}) =>
  item(id, { project: API, body: "", kind: "feature", priority: 2, blocked_by: [], sessions: [], updated: id, created: id, ...more });

let page: Page;
let composer: typeof import("./Composer");
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "What's next" });
const chip = (name: string) => screen.getByRole<HTMLSelectElement>("combobox", { name: new RegExp(`^${name}`) });
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const spawned = () => page.home.got("spawn").map((m) => m.spec);

async function open(props: { phone?: boolean; chat?: boolean } = {}, { box: far = false, items = [] as object[], sessions = [] as object[], size = "wide" as Size, ready = (_: Page) => {} } = {}) {
  page = await openPage({ size, box: far });
  page.http["/api/places"] = { body: { home: "/home/u", shell: "/usr/bin/fish", recent: [] } };
  for (const d of [page.home, page.box]) {
    d.answers.repos = { t: "repos", list: { repos: [repo(API), repo(WEB)], folders: [], hidden: [] } };
    d.answers.spawn = { t: "session", info: { id: 12 } };
    d.answers.start_chat = { t: "session", info: { id: 30 } };
    d.answers.launch_item = { t: "session", info: { id: 40 } };
    d.answers.add_item = { t: "item", item: { id: 9 } };
    d.answers.chat_settings = { t: "chat_settings", settings: { folder: "/home/u/chat", agent: "claude", model: "sonnet", env: "inherit", idle_minutes: 60 } };
    d.answers.list = { t: "sessions", sessions: d === page.home ? sessions : [] };
  }
  ready(page);
  await page.store.refresh();
  await page.push(page.home, { t: "items", items });
  composer = await import("./Composer");
  await page.show(<composer.Composer {...props} />);
}

afterEach(closePage);

describe("a line", () => {
  it("starts an agent in the repository it names, in a worktree of its own", async () => {
    await open();
    await page.fill(box(), "Fix the login page in api");
    expect(chip("Where it runs").value).toBe(API);
    await page.press("{Enter}");
    expect(spawned()).toMatchObject([{ command: ["claude", "Fix the login page in api"], cwd: API, name: "fix-the-login-page-in-api", worktree: "" }]);
    expect(page.hash()).toBe("#/s/12");
    expect(box().value).toBe("");
    expect(composer.composerDraft()).toBe("");
    expect(composer.lastRepo()).toBe(API);
    expect(composer.rememberedRan()).toEqual({ [API]: { agent: "claude" } });
  });

  it("leaves the Enter that ends a word being composed to the keyboard", async () => {
    await open();
    await page.fill(box(), "ログイン");
    fireEvent.keyDown(box(), { key: "Enter", isComposing: true });
    await page.pass();
    expect(spawned()).toEqual([]);
    expect(box().value).toBe("ログイン");
  });

  it("starts in your home folder when it names none", async () => {
    await open();
    await page.fill(box(), "tidy my notes");
    await page.click("Start");
    expect(spawned()).toMatchObject([{ cwd: "/home/u", worktree: null }]);
    expect(composer.lastRepo()).toBeNull();
  });

  it("goes where the chips say, on the agent they say, until the box is cleared", async () => {
    await open();
    await page.fill(box(), "fix api");
    await page.user.selectOptions(chip("Where it runs"), WEB);
    await page.user.selectOptions(chip("Agent and model"), "claude|opus");
    await page.press("{Enter}");
    // The chips had the keyboard: the Enter was theirs.
    expect(spawned()).toEqual([]);
    await page.click("Start");
    expect(spawned()).toMatchObject([{ command: ["claude", "--model", "opus", "fix api"], cwd: WEB }]);
    expect(chip("Where it runs").value).toBe("");
    // What it ran there last is what it offers next time.
    await page.fill(box(), "more in web");
    expect(chip("Agent and model").value).toBe("claude|opus");
  });

  it("runs with no repository when you pick none, though it names one", async () => {
    await open();
    await page.fill(box(), "ask about api");
    await page.user.selectOptions(chip("Where it runs"), "");
    await page.click("Start");
    expect(spawned()).toMatchObject([{ cwd: "/home/u", worktree: null }]);
  });

  it("keeps the draft and says why when it couldn't start", async () => {
    await open({}, { ready: (p) => (p.home.answers.spawn = new Error("no agent")) });
    await page.fill(box(), "fix api");
    await page.press("{Enter}");
    expect(page.toast()).toBe("Couldn't start: no agent");
    expect(box().value).toBe("fix api");
    expect(button("Start").disabled).toBe(false);
  });

  it("starts one however often you press Enter", async () => {
    await open();
    await page.fill(box(), "fix api");
    page.home.holding = true;
    await page.press("{Enter}{Enter}");
    expect(spawned()).toHaveLength(1);
  });

  it("takes a new line with Shift+Enter, and lets go with Escape", async () => {
    await open();
    await page.user.click(box());
    await page.press("one{Shift>}{Enter}{/Shift}two{Escape}");
    expect(box().value).toBe("one\ntwo");
    expect(document.activeElement).not.toBe(box());
    expect(spawned()).toEqual([]);
  });

  it("can't start while disconnected", async () => {
    await open();
    await page.fill(box(), "fix api");
    await page.drop(page.home);
    expect(button("Start").disabled).toBe(true);
    expect(button(/File to backlog/).disabled).toBe(true);
  });
});

describe("filing to the backlog", () => {
  it("files the line for its repository, and keeps the keyboard for the next", async () => {
    await open();
    await page.user.click(box());
    await page.press("Dark mode for web{Control>}{Enter}{/Control}");
    expect(page.home.got("add_item").map((m) => m.item)).toEqual([{ title: "", body: "Dark mode for web", kind: "feature", cwd: WEB, attachments: [] }]);
    expect(page.toast()).toBe("Filed to the backlog in web");
    expect(box().value).toBe("");
    expect(document.activeElement).toBe(box());
    expect(spawned()).toEqual([]);
  });

  it("files from the button too, and nothing when there's nothing", async () => {
    await open();
    await page.user.click(box());
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("add_item")).toEqual([]);
    await page.fill(box(), "an idea");
    await page.click(/File to backlog/);
    expect(page.toast()).toBe("Filed to the backlog");
  });

  it("keeps what you wrote when the daemon refuses", async () => {
    await open({}, { ready: (p) => (p.home.answers.add_item = new Error("disk full")) });
    await page.fill(box(), "an idea");
    await page.click(/File to backlog/);
    expect(page.toast()).toBe("Couldn't file it: disk full");
    expect(box().value).toBe("an idea");
  });
});

describe("several lines", () => {
  it("go to Start agents to be checked, the draft kept", async () => {
    await open();
    await page.fill(box(), "fix api\nfix web");
    expect(page.text()).toContain("2 tasks · an agent each");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/start");
    expect(composer.composerDraft()).toBe("fix api\nfix web");
    location.hash = "";
    await page.click("Review and start 2");
    expect(page.hash()).toBe("#/start");
    expect(spawned()).toEqual([]);
  });
});

describe("# finds a backlog item", () => {
  const items = [
    task(1, { title: "Login page" }),
    task(2, { title: "Login tests", blocked_by: [1] }),
    task(3, { title: "Login docs", sessions: [7], boot: 1 }),
    task(4, { title: "", body: "Login from the body\nmore" }),
    task(5, { title: "Login nowhere", project: null }),
  ];
  const hits = () => within(screen.getByRole("listbox")).queryAllByRole("option");
  const hit = (text: RegExp) => hits().find((h) => text.test(h.textContent!))!;

  it("starts a ready one", async () => {
    await open({}, { items });
    await page.fill(box(), "#1");
    expect(hits()).toHaveLength(1);
    await page.press("{Enter}");
    expect(page.home.got("launch_item")).toMatchObject([{ id: 1, agent: "claude", worktree: true }]);
    expect(page.hash()).toBe("#/s/40");
    expect(box().value).toBe("");
  });

  it("starts it on the agent it last ran on", async () => {
    await open({}, { items: [task(1, { launch: { agent: "codex" } })] });
    await page.fill(box(), "#1");
    await page.press("{Enter}");
    expect(page.home.got("launch_item")).toMatchObject([{ id: 1, agent: "codex" }]);
  });

  it("opens the session already on it", async () => {
    await open({}, { items, sessions: [agent(7)] });
    await page.fill(box(), "#3");
    expect(hits()[0].textContent).toContain("running");
    await page.press("{Enter}");
    expect(page.hash()).toBe("#/s/7");
    expect(page.home.got("launch_item")).toEqual([]);
  });

  it("says what a blocked one waits for, and doesn't start it", async () => {
    await open({}, { items });
    await page.fill(box(), "#login");
    expect(hits()).toHaveLength(5);
    expect(hit(/Login tests/).textContent).toContain("after api#1");
    expect(hit(/nowhere/).textContent).toContain("no repo");
    expect(hit(/from the body/).textContent).not.toContain("more");
    await page.user.click(hit(/Login tests/));
    expect(page.home.got("launch_item")).toEqual([]);
    expect(page.hash()).toBe("");
  });

  it("moves with the arrows, round the ends, and with the mouse", async () => {
    await open({}, { items });
    await page.fill(box(), "#login");
    const at = () => hits().findIndex((h) => h.getAttribute("aria-selected") === "true");
    await page.press("{ArrowDown}");
    expect(at()).toBe(1);
    await page.press("{ArrowUp}{ArrowUp}");
    expect(at()).toBe(4);
    await page.user.hover(hits()[2]);
    expect(at()).toBe(2);
    await page.fill(box(), "#login p");
    expect(at()).toBe(0);
  });

  it("says when nothing matches, and Enter does nothing", async () => {
    await open({}, { items });
    await page.fill(box(), "#zebra");
    expect(page.text()).toContain("No open item matches");
    await page.press("{Enter}");
    expect(page.hash()).toBe("");
  });

  it("says why an item couldn't start", async () => {
    await open({}, { items, ready: (p) => (p.home.answers.launch_item = new Error("its worktree exists")) });
    await page.fill(box(), "#1");
    await page.press("{Enter}");
    expect(page.toast()).toBe("Couldn't start: its worktree exists");
    expect(box().value).toBe("#1");
  });
});

describe("a plain shell", () => {
  it("opens where the place chip says", async () => {
    await open();
    await page.user.selectOptions(chip("Where it runs"), API);
    await page.click("Shell");
    expect(spawned()).toMatchObject([{ command: ["/usr/bin/fish"], cwd: API, worktree: null }]);
    expect(page.hash()).toBe("#/s/12");
  });

  it("says why it couldn't", async () => {
    await open({}, { ready: (p) => (p.home.answers.spawn = new Error("no pty")) });
    await page.click("Shell");
    expect(page.toast()).toBe("Couldn't start the shell: no pty");
  });
});

describe("a chat", () => {
  it("starts from the Chat section on the whole draft, on the model you pick", async () => {
    await open({ chat: true });
    await page.fill(box(), "#1 what is\nthis in api");
    expect(screen.queryByRole("button", { name: /File to backlog/ })).toBeNull();
    await page.user.selectOptions(chip("Model for this chat"), "opus");
    await page.click("Start");
    expect(page.home.got("start_chat")).toMatchObject([{ text: "#1 what is\nthis in api", model: "opus" }]);
    expect(page.hash()).toBe("#/chat/30");
    expect(spawned()).toEqual([]);
  });

  it("is a place the chip offers, and picking a repository leaves it", async () => {
    await open();
    await page.user.selectOptions(chip("Where it runs"), "Chat");
    expect(box().placeholder).toBe("Ask anything");
    await page.user.selectOptions(chip("Where it runs"), API);
    expect(box().placeholder).toMatch(/^Describe a task/);
    await page.user.selectOptions(chip("Where it runs"), "Chat");
    await page.fill(box(), "hello");
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("start_chat")).toMatchObject([{ text: "hello", model: null }]);
  });

  it("keeps the draft when it couldn't start", async () => {
    await open({ chat: true }, { ready: (p) => (p.home.answers.start_chat = new Error("no login")) });
    await page.fill(box(), "hello");
    await page.press("{Enter}");
    expect(page.toast()).toBe("Couldn't start the chat: no login");
    expect(box().value).toBe("hello");
  });

  it("starts on the chat host, never on home in its place", async () => {
    await open({ chat: true }, { box: true });
    page.home.answers.chat_host = { t: "hosts", hosts: ["box:7900"], chat_host: "box" };
    await page.store.setChatHost("box");
    await page.pass();
    await page.fill(box(), "hello");
    expect(within(chip("Where it runs")).getByRole("option", { name: "Chat on box" })).toBeTruthy();
    await page.drop(page.box, 4502);
    expect(screen.getByRole("status").textContent).toBe("box isn't connected");
    expect(button("Start").disabled).toBe(true);
    await page.press("{Enter}");
    expect([...page.home.got("start_chat"), ...page.box.got("start_chat")]).toEqual([]);
    expect(box().value).toBe("hello");
  });
});

describe("the box", () => {
  it("opens on the draft you left, and drops one that doesn't read", async () => {
    await open({}, { ready: (p) => p.local.setItem("valk.compose.draft", '"half a thought"') });
    expect(box().value).toBe("half a thought");
    closePage();
    await open({}, { ready: (p) => p.local.setItem("valk.compose.draft", "{") });
    expect(box().value).toBe("");
  });

  it("takes a draft given from elsewhere", async () => {
    await open();
    composer.setComposerDraft("from Start agents");
    await page.pass();
    expect(box().value).toBe("from Start agents");
  });

  it("gets the keyboard when asked, even before it's drawn", async () => {
    await open();
    expect(document.activeElement).not.toBe(box());
    composer.focusComposer();
    expect(document.activeElement).toBe(box());
    closePage();
    page = await openPage();
    composer = await import("./Composer");
    composer.focusComposer();
    await page.show(<composer.Composer />);
    expect(document.activeElement).toBe(box());
  });

  it("is one pill on a phone, with the same start", async () => {
    await open({ phone: true }, { size: "phone" });
    expect(box().placeholder).toBe("Start an agent…");
    await page.fill(box(), "fix api");
    await page.click("Start");
    expect(spawned()).toMatchObject([{ cwd: API }]);
  });
});

describe("the home pane", () => {
  const show = async (items: object[], ready = (_: Page) => {}) => {
    page = await openPage();
    page.home.answers.launch_item = { t: "session", info: { id: 40 } };
    page.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [1, 2], polled_at: 3, next_at: null, on: true };
    page.home.answers.supervisor_log = { t: "supervisor_log", entries: [{ at: Date.now() / 1000 - 240 }, { at: 1 }], on: true };
    ready(page);
    await page.push(page.home, { t: "items", items });
    composer = await import("./Composer");
    await page.show(<composer.HomePane />);
  };
  const starts = () => screen.getAllByRole<HTMLButtonElement>("button", { name: "Start" }).filter((b) => b.className.includes("ready-start"));

  it("offers the top three items ready to start, and starts one", async () => {
    await show([1, 2, 3, 4].map((n) => task(n)));
    const ready = within(screen.getByRole("region", { name: "Ready in the backlog" }));
    expect(ready.getByRole("link").textContent).toBe("all 4 in Backlog");
    expect(starts()).toHaveLength(3);
    await page.user.click(starts()[1]);
    expect(page.home.got("launch_item")).toMatchObject([{ id: 2 }]);
    expect(page.hash()).toBe("#/s/40");
  });

  // Needs you doesn't list what the supervisor offers, so it's ready here like the rest (#794).
  it("lists one the supervisor offers to start too", async () => {
    await show([task(1)]);
    await page.push(page.home, { t: "items", items: [task(1)], launches: [{ id: 3, project: API, item: 1, number: 1, title: "t", agent: "claude", why: "next", made: 1 }] });
    expect(starts()).toHaveLength(1);
  });

  it("moves through them with j and k, and lets go with Escape", async () => {
    await show([1, 2].map((n) => task(n)));
    starts()[0].focus();
    await page.press("j");
    expect(document.activeElement).toBe(starts()[1]);
    await page.press("jk");
    expect(document.activeElement).toBe(starts()[0]);
    await page.press("{Escape}");
    expect(document.activeElement).toBe(document.body);
  });

  it("says why one couldn't start", async () => {
    await show([task(1)], (p) => (p.home.answers.launch_item = new Error("busy")));
    await page.user.click(starts()[0]);
    expect(page.toast()).toBe("Couldn't start: busy");
    expect(starts()[0].disabled).toBe(false);
  });

  it("has no list when nothing is ready", async () => {
    await show([]);
    expect(screen.queryByRole("region", { name: "Ready in the backlog" })).toBeNull();
    expect(page.text()).toContain("Nothing needs you.");
  });

  it("ends on the supervisor's line, read again each minute", async () => {
    await show([]);
    expect(page.text()).toContain("supervisor on 2 PRs · last nudge 4m · History");
    page.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [], polled_at: 3, next_at: null, on: false };
    await page.pass(60_000);
    expect(page.text()).toContain("supervisor off");
  });
});
