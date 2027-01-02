// @vitest-environment happy-dom
// A session's page: its conversation and terminal, answering it, writing to it,
// its name, menu, keys, and the docs and changes beside it.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, grid, openPage, pickWord, screen, within, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const PROMPT = grid(["Bash command", "  rm -rf build", "", "Do you want to proceed?", "❯ 1. Yes", "  2. No, tell Claude what to do"]);
const doc = (key: string, title: string) => ({ id: Number(key), key, title, kind: "plan", path: `${title}.md`, by: "claude", created: "2026-01-15" });

let page: Page;
interface Setup {
  size?: Size;
  /** The session's own fields; `null` for one the daemon doesn't list. */
  info?: Parameters<typeof agent>[1] | null;
  others?: object[];
  docs?: object[] | Error;
  files?: object[];
  host?: string;
  ready?: (p: Page) => void;
}

/** Session 1's page, with an agent whose conversation the daemon follows. */
async function open({ size = "wide", info = {}, others = [], docs = [], files = [], host = "", ready }: Setup = {}) {
  page = await openPage({ size, box: host !== "" });
  const d = host ? page.box : page.home;
  d.answers.list = { t: "sessions", sessions: [...(info ? [agent(1, { chat: "/t.jsonl", ...info })] : []), ...others] };
  d.answers.docs = docs instanceof Error ? docs : { t: "docs", docs };
  d.answers.session_files = (m) => ({ t: "session_files", files, passing: (m.check as string[]).filter((p) => p !== "gone.md").map((p) => ({ given: p, path: p })) });
  page.http[host ? `/hosts/${host}/api/review/1` : "/api/review/1"] = { body: { root: "/r", branch: "b", files: [], omitted: 0 } };
  ready?.(page);
  await page.pass(5_000);
  const { SessionView } = await import("./SessionView");
  await page.store.open(1, host);
  await page.show(<SessionView id={1} host={host} />);
}
const shows = async (update: object, d = page.home) => {
  await page.push(d, { t: "screen", session: 1, update });
  await page.pass(100);
};
const says = (...items: object[]) => page.push(page.home, { t: "chat", session: 1, reset: true, items: items.map((i, n) => ({ id: `i${n}`, ...i })) });
const box = () => screen.getByPlaceholderText<HTMLTextAreaElement>("Message the session");
const tab = (name: string) => screen.getByRole("tab", { name });
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const beside = (name: string) => screen.queryByRole("complementary", { name });

afterEach(closePage);

describe("the head", () => {
  it("says what it is, how it is and since when", async () => {
    await open({ info: { name: "login", status: { state: "needs_input" } } });
    expect(screen.getByRole("heading").textContent).toBe("login");
    expect(page.text()).toContain("claude · needs input · 5m");
  });

  it("shows its number for one the daemon doesn't list", async () => {
    await open({ info: null });
    expect(screen.getByRole("heading").textContent).toBe("#1");
    expect(page.text()).toContain("idle");
  });

  it("goes back to where its kind lives", async () => {
    await open();
    await page.click("Back");
    expect(page.hash()).toBe("#/");
    closePage();
    await open({ info: { kind: "chat" } });
    await page.click("Back");
    expect(page.hash()).toBe("#/chat");
  });

  it("links to the chat it was moved from, while that chat names it", async () => {
    const from = { origin: { kind: "chat", name: "Ideas", session: 7 } };
    await open({ info: from, others: [agent(7, { kind: "chat", moved_to: [{ session: 1, cwd: "/r/api" }] })] });
    expect(screen.getByRole("link", { name: "'Ideas'" }).getAttribute("href")).toBe("#/chat/7");
    closePage();
    await open({ info: from });
    expect(page.text()).toContain("from chat 'Ideas'");
    expect(screen.queryByRole("link", { name: "'Ideas'" })).toBeNull();
  });
});

describe("its name", () => {
  const edit = async () => {
    await page.click("login");
    return screen.getByRole<HTMLInputElement>("textbox", { name: "Session name" });
  };
  const renames = () => page.home.got("rename").map((m) => m.name);

  it("saves with Enter or by leaving it, and a blank one goes back to its folder's", async () => {
    await open({ info: { name: "login" } });
    await page.fill(await edit(), " sign in ");
    await page.press("{Enter}");
    await page.fill(await edit(), " ");
    await page.user.click(box());
    await page.pass();
    expect(renames()).toEqual(["sign in", null]);
    expect(screen.queryByRole("textbox", { name: "Session name" })).toBeNull();
  });

  it("is still being typed when Enter picks an input method's word", async () => {
    await open({ info: { name: "login" } });
    const field = await edit();
    await page.fill(field, "日本");
    pickWord(field);
    await page.pass();
    expect(renames()).toEqual([]);
    expect(document.activeElement).toBe(field);
  });

  it("stays as it was with Escape, or when nothing changed", async () => {
    await open({ info: { name: "login" } });
    await page.fill(await edit(), "nope");
    await page.press("{Escape}");
    await edit();
    await page.press("{Enter}");
    expect(renames()).toEqual([]);
    expect(screen.getByRole("heading").textContent).toBe("login");
  });
});

describe("the conversation", () => {
  it("is what you and the agent said, with each tool's outcome", async () => {
    await open();
    expect(page.text()).toContain("Opening…");
    await says(
      { k: "user", text: "Fix login", at: null },
      { k: "tool", tool: "Bash", summary: "npm test", status: "denied", detail: { command: "npm test -- login" } },
      { k: "say", text: "It was a **typo**" },
      { k: "mark", text: "Compacted", at: null },
    );
    for (const t of ["Fix login", "npm test", "denied", "It was a typo", "Compacted", "Working…"]) expect(page.text()).toContain(t);
    expect(page.text()).not.toContain("npm test -- login");
    expect(screen.getByRole("button", { name: /^Bash/ }).getAttribute("aria-expanded")).toBe("false");
    await page.click(/^Bash/);
    expect(screen.getByRole("button", { name: /^Bash/ }).getAttribute("aria-expanded")).toBe("true");
    expect(page.text()).toContain("$ npm test -- login");
  });

  it("folds a run of tools into a line you can open", async () => {
    await open({ info: { status: { state: "idle" } } });
    await says(...[1, 2, 3].map((n) => ({ k: "tool", tool: "Bash", summary: `step ${n}`, status: "ok", detail: {} })), { k: "say", text: "Done" });
    const head = screen.getByRole("button", { name: "Ran 3 commands" });
    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(page.text()).not.toContain("step 2");
    await page.user.click(head);
    expect(page.text()).toContain("step 2");
  });

  it("shows an edit's lines, the ones that went and the ones that came", async () => {
    await open();
    await says({ k: "tool", tool: "Edit", summary: "src/a.ts (+2/-1)", status: "ok", detail: { file: "src/a.ts", diff: "-old\n+new\n+more" } });
    await page.click(/^Edit/);
    expect([...document.querySelectorAll(".diff-add")].map((e) => e.textContent!.trim())).toEqual(expect.arrayContaining(["+new", "+more"]));
    expect(page.text()).toContain("a.ts +2 −1");
  });

  it("starts, for one moved from a chat, on a card that says so", async () => {
    await open({ info: { origin: { kind: "chat", name: "Ideas", session: 7 } } });
    await says({ k: "user", text: "Moved from chat 'Ideas': read brief.md", at: null });
    expect(page.text()).toContain("Moved from chat 'Ideas'It starts on the summary you reviewed");
    expect(page.text()).not.toContain("brief.md");
  });

  it("ends, for a chat, on where it moved to", async () => {
    await open({ info: { kind: "chat", moved_to: [{ session: 5, cwd: "/r/api" }, { session: 0, cwd: "/r/web" }] }, others: [agent(5, { origin: { kind: "chat", name: "s1", session: 1 } })] });
    await says({ k: "say", text: "Off it goes" });
    expect(screen.getByRole("link", { name: "Moved to api · session 5 →" }).getAttribute("href")).toBe("#/s/5");
    expect(page.text()).toContain("Moved to web");
    expect(page.text()).toContain("doesn't reach them");
  });

  it("ends on what's next: the changes to review, or what it waits for", async () => {
    await open({ info: { status: { state: "review_ready" } } });
    await says({ k: "say", text: "Done" });
    expect(screen.getByRole("link", { name: "Review the changes" }).getAttribute("href")).toBe("#/s/1/review");
    closePage();
    await open({ info: { status: { state: "blocked", summary: "a login" } } });
    await says({ k: "say", text: "Hm" });
    expect(page.text()).toContain("Waiting on you: a login.");
    await page.click("Open the terminal");
    expect(tab("Terminal").getAttribute("aria-selected")).toBe("true");
  });

  it("stays at its end when the answer panel takes room under it, unless you scrolled away (#710)", async () => {
    const watching = new Set<() => void>();
    const Real = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class {
      f: () => void;
      constructor(f: () => void) { this.f = f; }
      observe(el: Element) { if (el.classList.contains("chat")) watching.add(this.f); }
      unobserve() {}
      disconnect() { watching.delete(this.f); }
    } as unknown as typeof ResizeObserver;
    let room = 500;
    const sizes = [vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(1000), vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(() => room)];
    try {
      await open();
      await says({ k: "say", text: "Hm" });
      const chat = document.querySelector(".chat")!;
      const resize = (to: number) => {
        room = to;
        // The browser reports the scroll to the old end first, then the new size.
        chat.scrollTop = 500;
        fireEvent.scroll(chat);
        watching.forEach((f) => f());
      };
      resize(300);
      expect(chat.scrollTop).toBe(1000);
      chat.scrollTop = 100;
      fireEvent.scroll(chat);
      room = 200;
      watching.forEach((f) => f());
      expect(chat.scrollTop).toBe(100);
    } finally {
      sizes.forEach((m) => m.mockRestore());
      globalThis.ResizeObserver = Real;
    }
  });

  it("says when there's none to read, and leads to the terminal", async () => {
    await open();
    await page.push(page.home, { t: "chat", session: 1, reset: true, items: [], missing: true });
    expect(page.text()).toContain("No conversation to show yet.");
    await page.click("Show the terminal");
    expect(tab("Terminal").getAttribute("aria-selected")).toBe("true");
  });
});

describe("chat or terminal", () => {
  it("is the one you last chose, but a chat opens in Chat", async () => {
    await open();
    await page.click("Terminal", "tab");
    await shows(grid(["$ make", "ok"]));
    expect(page.text()).toContain("$ make");
    expect(page.local.getItem("valk.mode")).toBe("terminal");
    await page.press("t");
    expect(tab("Chat").getAttribute("aria-selected")).toBe("true");
    closePage();
    const kept = (p: Page) => p.local.setItem("valk.mode", "terminal");
    await open({ ready: kept });
    expect(tab("Terminal").getAttribute("aria-selected")).toBe("true");
    closePage();
    await open({ info: { kind: "chat" }, ready: kept });
    expect(tab("Chat").getAttribute("aria-selected")).toBe("true");
    await page.click("Terminal", "tab");
    await page.click("Chat", "tab");
    expect(page.local.getItem("valk.mode")).toBe("terminal");
  });

  it("is the terminal alone for a program that isn't an agent", async () => {
    await open({ info: { chat: null }, size: "phone" });
    expect(screen.queryByRole("tab")).toBeNull();
    await shows(grid(["$ top"]));
    expect(page.text()).toContain("$ top");
  });

  it("wraps on a phone and keeps the grid on a wide screen, or as you chose", async () => {
    await open({ info: { chat: null }, size: "phone" });
    await page.click("Show the grid");
    expect(page.local.getItem("valk.view")).toBe("grid");
    closePage();
    await open({ info: { chat: null } });
    expect(button("Reflow")).toBeTruthy();
    closePage();
    await open({ info: { chat: null }, ready: (p) => p.local.setItem("valk.view", "reflow") });
    expect(button("Show the grid")).toBeTruthy();
  });
});

describe("answering it", () => {
  const choices = () => screen.getByRole("group", { name: /./ });

  it("shows the question in full with its choices, and sends the one you pick", async () => {
    await open({ info: { status: { state: "needs_input", ask: "permission" } } });
    await shows(PROMPT);
    expect(choices().getAttribute("aria-labelledby")).toBe("dock-question");
    expect(document.getElementById("dock-question")!.textContent).toContain("rm -rf build");
    page.home.holding = true;
    await page.click(/No, tell Claude/);
    await page.pass(500);
    expect(page.home.typed(1)).toEqual(["\x1b[B", "\r"]);
    expect(choices().getAttribute("aria-busy")).toBe("true");
    expect(within(choices()).getAllByRole<HTMLButtonElement>("button").every((b) => b.disabled)).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.toast()).toBe("No, tell Claude what to do ✓");
  });

  it("says what it waits for once: in the panel, or in the chat with no panel (#721)", async () => {
    await open({ info: { status: { state: "needs_input", ask: "permission", summary: "Permission: Bash rm -rf build" } } });
    await says({ k: "say", text: "Hm" });
    expect(page.text()).toContain("Waiting on you: Permission: Bash rm -rf build.");
    await shows(PROMPT);
    expect(choices()).toBeTruthy();
    expect(page.text()).not.toContain("Waiting on you");
    await shows(grid(["Please sign in"]));
    expect(page.text()).toContain("Waiting on you");
  });

  it("has the key row in the chat on a touch screen only, and in a phone's terminal (#721)", async () => {
    await open();
    expect(button("esc")).toBeNull();
    closePage();
    await open({ size: "phone" });
    expect(button("esc")).toBeTruthy();
    await page.click("Terminal", "tab");
    expect(button("esc")).toBeTruthy();
  });

  it("offers them again when the answer didn't go through", async () => {
    await open({ info: { status: { state: "needs_input" } } });
    await shows(PROMPT);
    page.home.answers.hello = new Error("gone");
    await page.click(/Yes/);
    await page.pass(500);
    expect(page.toast()).toBe("Didn't go through; try again");
    expect(choices().getAttribute("aria-busy")).toBe("false");
  });

  it("has no buttons over a terminal you type into", async () => {
    await open({ info: { status: { state: "needs_input" } }, ready: (p) => p.local.setItem("valk.mode", "terminal") });
    await shows(PROMPT);
    expect(button(/^.?Yes/)).toBeNull();
    expect(screen.queryByPlaceholderText("Message the session")).toBeNull();
    await page.resize("phone");
    expect(button(/Yes/)).toBeTruthy();
    expect(box()).toBeTruthy();
  });

  it("goes to the session's own machine", async () => {
    await open({ host: "box", info: { status: { state: "needs_input" } } });
    await shows(PROMPT, page.box);
    await page.click(/Yes/);
    await page.pass(500);
    expect(page.box.typed(1)).toEqual(["\r"]);
    expect(page.home.typed(1)).toEqual([]);
  });
});

describe("writing to it", () => {
  const file = (name: string) => new File(["x"], name, { type: "text/plain" });
  const upload = "/api/upload?name=notes.txt";

  it("sends the text, then Enter, and clears the box and its draft", async () => {
    await open();
    await page.user.click(box());
    await page.press("go on");
    expect(page.local.getItem("valk.draft.1")).toBe("go on");
    await page.press("{Enter}");
    await page.pass(1_000);
    expect(page.home.typed(1)).toEqual(["go on", "\r"]);
    expect(box().value).toBe("");
    expect(page.local.getItem("valk.draft.1")).toBeNull();
  });

  it("isn't sent by the Enter that picks an input method's word", async () => {
    await open();
    await page.fill(box(), "日本");
    pickWord(box());
    await page.pass(1_000);
    expect(page.home.typed(1)).toEqual([]);
    expect(box().value).toBe("日本");
  });

  it("keeps the keyboard on an input method's Escape", async () => {
    await open();
    await page.fill(box(), "日本");
    pickWord(box(), "Escape");
    expect(document.activeElement).toBe(box());
  });

  it("opens on the draft you left, and lets go of the keyboard with Escape", async () => {
    await open({ ready: (p) => p.local.setItem("valk.draft.1", "half") });
    expect(box().value).toBe("half");
    await page.user.click(box());
    await page.press("{Escape}");
    expect(document.activeElement).not.toBe(box());
    expect(box().value).toBe("half");
  });

  it("keeps each session's draft to itself", async () => {
    await open({ others: [agent(2, { chat: "/t" })] });
    await page.fill(box(), "for one");
    const { SessionView } = await import("./SessionView");
    const to = async (id: number) => (await page.store.open(id), await page.turn(<SessionView id={id} />));
    await to(2);
    expect(box().value).toBe("");
    await page.fill(box(), "for two");
    await to(1);
    expect(box().value).toBe("for one");
  });

  it("takes a new line with a phone's Enter, and its button sends", async () => {
    await open({ size: "phone" });
    expect(button("Send")!.disabled).toBe(true);
    await page.user.click(box());
    await page.press("a{Enter}b");
    expect(page.home.typed(1)).toEqual([]);
    await page.click("Send");
    expect(page.home.typed(1)[0]).toBe("a\rb");
  });

  it("keeps what you wrote when nothing could be sent", async () => {
    await open();
    await page.fill(box(), "go on");
    await page.drop(page.home);
    await page.click("Send");
    expect(page.toast()).toBe("not connected; nothing was sent");
    expect(box().value).toBe("go on");
  });

  it("attaches files, waiting for them before it sends", async () => {
    await open({ ready: (p) => (p.http[upload] = { body: { path: "/up/notes.txt" } }) });
    const pick = document.querySelector<HTMLInputElement>('input[type="file"]')!;
    await page.user.upload(pick, [file("notes.txt")]);
    await page.pass();
    expect(page.asked.map((a) => a.path)).toContain(upload);
    await page.click("Send");
    await page.pass(1_000);
    expect(page.home.typed(1)).toEqual(["/up/notes.txt", " ", "\r"]);
    expect(button("Remove notes.txt")).toBeNull();
  });

  it("takes a pasted file, which you can remove", async () => {
    await open({ ready: (p) => (p.http[upload] = { body: { path: "/up/notes.txt" } }) });
    const data = new DataTransfer();
    data.items.add(file("notes.txt"));
    await page.user.click(box());
    await page.user.paste(data);
    await page.pass();
    await page.click("Remove notes.txt");
    expect(button("Send")!.disabled).toBe(true);
  });

  it("says why a file couldn't be sent, and drops it", async () => {
    await open({ ready: (p) => (p.http[upload] = { status: 413, body: "too big" }) });
    await page.user.upload(document.querySelector<HTMLInputElement>('input[type="file"]')!, [file("notes.txt")]);
    await page.pass();
    expect(page.toast()).toBe("notes.txt: too big");
    expect(button("Remove notes.txt")).toBeNull();
  });

  it("takes a dropped file, and leaves dropped text to the browser", async () => {
    await open({ ready: (p) => (p.http[upload] = { body: { path: "/up/notes.txt" } }) });
    const drop = (dataTransfer: object) => fireEvent.drop(box(), { dataTransfer });
    expect(drop({ files: [], types: ["text/plain"] })).toBe(true);
    expect(drop({ files: [file("notes.txt")], types: ["Files"] })).toBe(false);
    await page.pass();
    expect(button("Remove notes.txt")).toBeTruthy();
  });

  it("has the keys a phone lacks", async () => {
    await open({ size: "phone" });
    for (const k of ["esc", "⇧⇥", "↑", "^C"]) await page.click(k);
    expect(page.home.typed(1)).toEqual(["\x1b", "\x1b[Z", "\x1b[A", "\x03"]);
  });
});

describe("its menu", () => {
  const menu = async (name: string | RegExp) => {
    if (!screen.queryByRole("menu")) await page.click("Session menu");
    await page.click(name, "menuitem");
  };

  it("renames, reviews, watches and files it to the backlog", async () => {
    await open({ info: { name: "login" }, ready: (p) => (p.home.answers.adopt_session = { t: "item", item: { number: 9, title: "login" } }) });
    await menu("Rename");
    expect(screen.getByRole<HTMLInputElement>("textbox", { name: "Session name" }).value).toBe("login");
    await menu("Watch");
    expect(page.home.got("board")).toEqual([{ t: "board", session: 1, on: true }]);
    expect(page.toast()).toBe("Watching login");
    await menu("Add to the backlog");
    expect(page.toast()).toBe("Adopted as #9 login");
    await menu("Review changes");
    expect(page.hash()).toBe("#/s/1/review");
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("stops watching one you watch, and doesn't file one that's on an item", async () => {
    await open({ info: { board: 1 } });
    await page.push(page.home, { t: "items", items: [item(3, { boot: 1, sessions: [1] })] });
    await menu("Stop watching");
    expect(page.home.got("board")).toEqual([{ t: "board", session: 1, on: false }]);
    await page.click("Session menu");
    expect(screen.queryByRole("menuitem", { name: "Add to the backlog" })).toBeNull();
  });

  it("closes the session on the second tap only", async () => {
    await open();
    await menu("Close");
    expect(page.home.got("kill")).toEqual([]);
    await menu("Close claude? Tap again");
    expect(page.home.got("kill")).toEqual([{ t: "kill", session: 1 }]);
    expect(page.hash()).toBe("#/");
  });

  it("closes a finished one with its close-out", async () => {
    await open({ info: { status: { state: "review_ready" }, work: { close: { kind: "clear" } } } });
    await menu("Close");
    await menu(/Tap again/);
    expect(page.home.got("close_out")).toEqual([{ t: "close_out", session: 1, act: "close" }]);
    expect(page.home.got("kill")).toEqual([]);
  });

  const shipped = () => page.home.got("change_item");
  const onItem = (more: object = {}, ...others: object[]) =>
    page.push(page.home, { t: "items", items: [item(4, { boot: 1, sessions: [1], ...more }), ...(others as ReturnType<typeof item>[])] });

  it("ships its item on the second tap, stays, and offers to close", async () => {
    await open({ info: { status: { state: "idle" } }, ready: (p) => {
      p.home.answers.change_item = { t: "item", item: { number: 4, title: "x" } };
      p.home.answers.close_out = { t: "text", text: "closed" };
    } });
    await onItem();
    await menu("Ship #4");
    expect(shipped()).toEqual([]);
    await menu("Ship #4? · Tap again");
    expect(shipped()).toEqual([{ t: "change_item", id: 4, change: { do: "status", status: "shipped" } }]);
    expect(page.toast()).toContain("Shipped #4");
    expect(page.home.got("close_out")).toEqual([]);
    expect(screen.queryByRole("menu")).toBeNull();
    const offer = page.state().toast!.action!;
    expect(offer.label).toBe("Close");
    offer.run();
    await page.pass();
    expect(page.home.got("close_out")).toEqual([{ t: "close_out", session: 1, act: "close" }]);
    expect(page.hash()).toBe("#/");
  });

  it("says what shipping leaves behind before the second tap", async () => {
    await open({ info: { status: { state: "working" } } });
    await onItem({ pr: "https://github.com/o/r/pull/7" }, item(5, { parent: 4 }));
    await menu("Ship #4");
    expect(screen.getByRole("menuitem", { name: /^Ship/ }).textContent).toBe(
      "Ship #4? · PR #7 not seen merged · 1 piece open · agent still working · Tap again",
    );
    // Close asks for its own two taps.
    await menu("Close");
    expect(screen.getByRole("menuitem", { name: /^Ship/ }).textContent).toBe("Ship #4");
  });

  it("says why it wasn't shipped, and offers no Close", async () => {
    await open({ ready: (p) => (p.home.answers.change_item = new Error("its draft waits on you")) });
    await onItem();
    await menu("Ship #4");
    await menu(/Tap again/);
    expect(page.toast()).toBe("Can't ship #4: its draft waits on you");
    expect(page.state().toast!.action).toBeUndefined();
  });

  it("has nothing to ship on no item or a closed one, and closes a shipped one's worktree with it", async () => {
    await open({ ready: (p) => (p.home.answers.close_out = { t: "text", text: "closed" }) });
    await page.click("Session menu");
    expect(screen.queryByRole("menuitem", { name: /^Ship/ })).toBeNull();
    await onItem({ status: "shipped", checkout: "/w/app-4" });
    expect(screen.queryByRole("menuitem", { name: /^Ship/ })).toBeNull();
    await menu("Close");
    await menu(/Tap again/);
    expect(page.home.got("close_out")).toEqual([{ t: "close_out", session: 1, act: "close" }]);
    expect(page.home.got("kill")).toEqual([]);
  });

  it("goes away with a tap beside it", async () => {
    await open();
    await page.click("Session menu");
    await page.user.click(document.querySelector(".scrim")!);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("the keys", () => {
  it("scroll the conversation", async () => {
    await open();
    await says({ k: "say", text: "long" });
    const el = document.querySelector<HTMLElement>(".chat")!;
    const moves: unknown[] = [];
    el.scrollBy = ((o: ScrollToOptions) => void moves.push(["by", o.top])) as never;
    el.scrollTo = ((o: ScrollToOptions) => void moves.push(["to", o.top])) as never;
    Object.defineProperties(el, { clientHeight: { value: 600 }, scrollHeight: { value: 2000 } });
    await page.press("jkgG{Control>}du{/Control}");
    expect(moves).toEqual([["by", 80], ["by", -80], ["to", 0], ["to", 2000], ["by", 300], ["by", -300]]);
  });

  it("go to the box, the review, Watch and home", async () => {
    await open({ host: "box" });
    await page.press("i");
    expect(document.activeElement).toBe(box());
    // Typed, not a shortcut.
    await page.press("rq");
    expect(page.hash()).toBe("");
    await page.press("{Escape}r");
    expect(page.hash()).toBe("#/s/1@box/review");
    await page.press("f");
    expect(page.box.got("board")).toEqual([{ t: "board", session: 1, on: true }]);
    await page.press("q");
    expect(page.hash()).toBe("#/");
  });
});

describe("beside it", () => {
  const DOCS = "Docs and files from this session";

  it("lists the docs and files it wrote, and closes again", async () => {
    await open({ docs: [doc("3", "Plan")], files: [{ path: "notes.md", size: 10 }] });
    await page.click(`${DOCS} (2)`);
    expect(beside(DOCS)!.textContent).toContain("Plan");
    expect(beside(DOCS)!.textContent).toContain("notes.md");
    await page.press("D");
    expect(beside(DOCS)).toBeNull();
  });

  it("opens the only one straight away", async () => {
    await open({ docs: [doc("3", "Plan")], ready: (p) => (p.home.answers.open_doc = { t: "doc", doc: { ...doc("3", "Plan"), text: "# Plan\nStep one" } }) });
    await page.press("D");
    expect(page.home.got("open_doc")).toMatchObject([{ key: "3" }]);
    closePage();
    await open({ files: [{ path: "notes.md", size: 10 }], ready: (p) => (p.home.answers.read_session_file = { t: "session_file_text", file: { path: "notes.md", size: 10 }, text: "Remember the milk" }) });
    await page.press("D");
    expect(beside(DOCS)!.textContent).toContain("Remember the milk");
  });

  it("says why they couldn't be listed", async () => {
    await open({ docs: new Error("disk gone") });
    expect(button(/^Docs and files/)).toBeNull();
    await page.press("D");
    expect(beside(DOCS)!.textContent).toContain("Couldn't list them: disk gone");
  });

  it("shows its changes in the same place, one pane at a time", async () => {
    await open({ docs: [doc("3", "Plan"), doc("4", "Notes")] });
    await page.press("C");
    expect(button("Changes in this session")!.getAttribute("aria-pressed")).toBe("true");
    expect(page.asked.map((a) => a.path)).toContain("/api/review/1");
    await page.press("D");
    expect(beside(DOCS)).toBeTruthy();
    expect(button("Changes in this session")!.getAttribute("aria-pressed")).toBe("false");
    await page.press("C");
    expect(beside(DOCS)).toBeNull();
    await page.click("Changes in this session");
    expect(button("Changes in this session")!.getAttribute("aria-pressed")).toBe("false");
  });

  it("closes when another session takes the page", async () => {
    await open({ docs: [doc("3", "Plan"), doc("4", "Notes")], others: [agent(2, { name: "other", chat: "/t" })] });
    await page.press("D");
    const { SessionView } = await import("./SessionView");
    await page.store.open(2);
    await page.turn(<SessionView id={2} />);
    expect(screen.getByRole("heading").textContent).toBe("other");
    expect(beside(DOCS)).toBeNull();
  });

  it("links the files it mentions that you may read, asking once for each", async () => {
    await open({ ready: (p) => (p.home.answers.read_session_file = { t: "session_file_text", file: { path: "docs/a.md", size: 1 }, text: "Alpha" }) });
    await says({ k: "say", text: "Wrote `docs/a.md`, not `gone.md`, then `docs/a.md` again" });
    await page.pass(100);
    expect(page.home.got("session_files").map((m) => m.check).filter((c) => (c as string[]).length)).toEqual([["docs/a.md", "gone.md"]]);
    const links = screen.getAllByRole("button", { name: "docs/a.md" });
    expect(links).toHaveLength(2);
    expect(button("gone.md")).toBeNull();
    await page.user.click(links[0]);
    await page.pass();
    expect(beside(DOCS)!.textContent).toContain("Alpha");
  });
});

describe("a chat", () => {
  it("can move to a project, while it runs here", async () => {
    await open({ info: { kind: "chat" } });
    await page.press("m");
    expect(screen.getByRole("dialog")).toBeTruthy();
    closePage();
    await open({ info: { kind: "chat" }, size: "phone" });
    await page.click("Move");
    expect(screen.getByRole("dialog")).toBeTruthy();
    closePage();
    await open({ info: { kind: "chat" }, host: "box" });
    expect(button("Move to a project")).toBeNull();
    await page.press("m");
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("beside another machine's session of the same number", () => {
  const go = async (host: string) => {
    const { SessionView } = await import("./SessionView");
    await page.store.open(1, host);
    await page.turn(<SessionView id={1} host={host} />);
  };
  const both = async (setup: Setup = {}, home: object = {}) => {
    await open({ ...setup, host: "box", ready: (p) => {
      p.home.answers.list = { t: "sessions", sessions: [agent(1, { name: "here", chat: "/h.jsonl", ...home }), agent(7, { name: "not box's" })] };
      setup.ready?.(p);
    } });
  };

  it("keeps a draft for each: words for one never sit in the other's box", async () => {
    await both();
    await page.fill(box(), "for box");
    await go("");
    expect(box().value).toBe("");
    await page.fill(box(), "for home");
    await go("box");
    expect(box().value).toBe("for box");
    await page.click("Send");
    await page.pass(1_000);
    expect(page.box.typed(1)).toEqual(["for box", "\r"]);
    expect(page.home.typed(1)).toEqual([]);
    expect(page.local.getItem("valk.draft.1")).toBe("for home");
  });

  it("dims the choices of the one you answered, and only its", async () => {
    const waits = { status: { state: "needs_input" } };
    await both({ info: waits }, waits);
    await shows(PROMPT, page.box);
    page.box.holding = true;
    await page.click(/No, tell Claude/);
    await page.pass(500);
    const busy = () => document.querySelector(".dock-choices")!.getAttribute("aria-busy");
    expect(busy()).toBe("true");
    expect(button(/No, tell Claude/)!.className).toContain("sent");
    await go("");
    await shows(PROMPT);
    expect(busy()).toBe("false");
    page.box.release();
    await page.pass();
  });

  it("links to the review of its own", async () => {
    await both({ info: { status: { state: "review_ready" } } });
    await page.push(page.box, { t: "chat", session: 1, reset: true, items: [{ k: "say", id: "a", text: "Done" }] });
    expect(screen.getByRole("link", { name: "Review the changes" }).getAttribute("href")).toBe("#/s/1@box/review");
    await page.press("C");
    expect(within(beside("Changes in this session")!).getByRole("link", { name: "Review" }).getAttribute("href")).toBe("#/s/1@box/review");
  });

  it("links a chat's moves to sessions there, and a session back to its chat there", async () => {
    const moved = agent(7, { name: "moved", origin: { kind: "chat", session: 1, name: "Trip" } });
    await both({ info: { kind: "chat", moved_to: [{ session: 7, cwd: "/r/api" }] }, others: [moved] });
    await page.push(page.box, { t: "chat", session: 1, reset: true, items: [{ k: "say", id: "a", text: "Hi" }] });
    expect(screen.getByRole("link", { name: /Moved to api/ }).getAttribute("href")).toBe("#/s/7@box");
    closePage();
    const chat = agent(7, { kind: "chat", moved_to: [{ session: 1, cwd: "/r/api" }] });
    await both({ info: { origin: { kind: "chat", session: 7, name: "Trip" } }, others: [chat] });
    await page.push(page.box, { t: "chat", session: 1, reset: true, items: [{ k: "user", id: "a", text: "Moved from chat 'Trip': read brief.md" }] });
    expect(screen.getByRole("link", { name: "'Trip'" }).getAttribute("href")).toBe("#/chat/7@box");
    expect(screen.getByRole("link", { name: /open the chat/i }).getAttribute("href")).toBe("#/chat/7@box");
  });

  it("starts over: the menu, a half-typed name, its docs pane and docs are the other's", async () => {
    await both({ docs: [doc("1", "Box plan"), doc("2", "Box notes")] });
    page.home.answers.docs = { t: "docs", docs: [] };
    await page.press("D");
    expect(beside("Docs and files from this session")?.textContent ?? page.text()).toContain("Box plan");
    await page.click("s1");
    await page.fill(screen.getByRole("textbox", { name: "Session name" }), "half");
    await go("");
    expect(page.text()).not.toContain("Box plan");
    expect(document.querySelector(".session-docs")).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Session name" })).toBeNull();
    expect([page.home.got("rename"), page.box.got("rename")]).toEqual([[], []]);
    expect(screen.getByRole("heading").textContent).toBe("here");
  });

  it("asks the machine it's on about the files its chat mentions", async () => {
    await both();
    await go("");
    await page.push(page.home, { t: "chat", session: 1, reset: true, items: [{ k: "say", id: "a", text: "See `src/a.md`." }] });
    await page.pass(100);
    const asked = (d: Page["home"]) => d.got("session_files").some((m) => (m.check as string[]).includes("src/a.md"));
    expect([asked(page.home), asked(page.box)]).toEqual([true, false]);
  });
});

describe("when it ends", () => {
  it.each([
    [2, "Exited with code 2."],
    [null, "Exited."],
  ])("with code %s it says so, and takes no more", async (code, line) => {
    await open();
    await page.push(page.home, { t: "exited", session: 1, code });
    expect(page.text()).toContain(line);
    expect(page.text()).toContain("claude · exited");
    expect(screen.queryByPlaceholderText("Message the session")).toBeNull();
  });
});

it("opens with the keyboard in the box when you came to reply", async () => {
  page = await openPage();
  page.home.answers.list = { t: "sessions", sessions: [agent(1, { chat: "/t.jsonl" })] };
  await page.pass(5_000);
  const { openToReply } = await import("../lib/reply");
  const { SessionView } = await import("./SessionView");
  openToReply(1);
  await page.show(<SessionView id={1} />);
  await page.pass(50);
  expect(document.activeElement).toBe(box());
});
