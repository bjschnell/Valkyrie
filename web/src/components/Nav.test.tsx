// @vitest-environment happy-dom
// The app's shell: the rail and tab bar, the tabs in a section, the palette, the
// '?' sheet, toasts, and what's said when the daemon is out of reach.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, NOON, openPage, pickWord, screen, within, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

let page: Page;
const decision = { id: 5, project: "/r/api", title: "Tabs, not spaces", body: "", kind: "decision", status: "proposed", created: NOON / 1000, updated: 7, provenance: { by: "claude" }, fresh: { confirmed: 0 } };

afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("the sections", () => {
  const button = (name: string | RegExp) => screen.getByRole("button", { name });

  it("are on the rail, with what waits on you on Home", async () => {
    page = await openPage();
    const { Rail } = await import("./Nav");
    await page.show(<Rail at="backlog" />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["New session", "Home", "Flow", "Backlog", "Chat", "Jobs", "Memory", "History", "Settings"]);
    expect(button("Backlog").getAttribute("aria-current")).toBe("page");
    await page.push(page.home, { t: "queue", items: [{ session: 1, name: "s1", status: agent(1, { status: { state: "needs_input" } }).status }] });
    expect(button("Home, 1").textContent).toContain("1");
    await page.click("Jobs");
    expect(page.hash()).toBe("#/jobs");
    await page.click("New session");
    expect(page.hash()).toBe("#/new");
    await page.turn(<Rail at="chat" />);
    document.body.insertAdjacentHTML("beforeend", '<textarea class="composer-text"></textarea>');
    await page.click("New chat");
    expect(document.activeElement!.className).toBe("composer-text");
    document.querySelector(".composer-text")!.remove();
    expect(page.hash()).toBe("#/chat");
  });

  it("add no step to the history for the one you're on", async () => {
    page = await openPage();
    const { TabBar } = await import("./Nav");
    await page.show(<TabBar at="inbox" />);
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Home", "Flow", "Backlog", "Chat", "More"]);
    await page.click("Home");
    expect(page.hash()).toBe("");
    await page.click("Chat");
    await page.click("Home");
    expect(page.hash()).toBe("#/");
  });

  it("load ahead when pointed at", async () => {
    page = await openPage();
    await page.pass(5_000);
    const { TabBar } = await import("./Nav");
    await page.show(<TabBar at="inbox" />);
    const asked = page.home.got("history").length;
    await page.click("More");
    await page.user.hover(button("History"));
    await page.pass();
    expect(page.home.got("history").length).toBe(asked + 1);
  });

  it("never count past 99", async () => {
    page = await openPage();
    const queue = Array.from({ length: 120 }, (_, i) => ({ session: i + 1, name: `s${i}`, status: agent(i + 1, { status: { state: "needs_input" } }).status }));
    await page.push(page.home, { t: "queue", items: queue });
    const { TabBar } = await import("./Nav");
    await page.show(<TabBar at={null} />);
    expect(button("Home, 120").textContent).toContain("99+");
  });
});

describe("More, on a phone (#806)", () => {
  const more = () => screen.getByRole("button", { name: "More" });
  const list = () => screen.queryByRole("list", { name: "More" });
  const focused = () => document.activeElement?.textContent;
  const open = async (at: "inbox" | "memory" | "settings" = "inbox") => {
    page = await openPage({ size: "phone" });
    const { TabBar } = await import("./Nav");
    await page.show(<TabBar at={at} />);
  };

  it("lists the other sections and Settings, and says whether it's open", async () => {
    await open();
    expect(more().getAttribute("aria-expanded")).toBe("false");
    await page.click("More");
    expect(more().getAttribute("aria-expanded")).toBe("true");
    expect(within(list()!).getAllByRole("button").map((b) => b.textContent)).toEqual(["Jobs", "Memory", "History", "Settings"]);
    await page.click("More");
    expect(list()).toBeNull();
  });

  it("is lit on one of its pages, which the menu marks", async () => {
    await open();
    expect(more().hasAttribute("aria-current")).toBe(false);
    const { TabBar } = await import("./Nav");
    for (const [at, name] of [["jobs", "Jobs"], ["memory", "Memory"], ["history", "History"], ["settings", "Settings"]] as const) {
      await page.turn(<TabBar at={at} />);
      expect(more().hasAttribute("aria-current")).toBe(true);
      await page.click("More");
      expect(list()!.querySelector("[aria-current=page]")?.textContent).toBe(name);
      await page.click("More");
    }
  });

  it("closes on a page picked, the one you're on too, a tap outside, and a move elsewhere", async () => {
    await open("memory");
    await page.click("More");
    await page.click("Jobs");
    expect([page.hash(), list()]).toEqual(["#/jobs", null]);
    await page.click("More");
    await page.click("Jobs");
    expect([page.hash(), list()]).toEqual(["#/jobs", null]);
    await page.click("More");
    await page.user.click(document.querySelector(".scrim")!);
    expect([page.hash(), list()]).toEqual(["#/jobs", null]);
    await page.click("More");
    await page.click("Chat");
    await page.pass();
    expect([page.hash(), list()]).toEqual(["#/chat", null]);
  });

  it("stays open when the move before it is told late", async () => {
    await open();
    await page.click("More");
    window.dispatchEvent(new Event("hashchange"));
    await page.pass();
    expect(list()).toBeTruthy();
  });

  it("works from the keyboard", async () => {
    await open();
    more().focus();
    await page.press("{Enter}");
    expect(focused()).toBe("Jobs");
    await page.press("{ArrowUp}");
    expect(focused()).toBe("Settings");
    await page.press("{ArrowDown}{ArrowDown}");
    expect(focused()).toBe("Memory");
    await page.press("{End}");
    expect(focused()).toBe("Settings");
    await page.press("{Home}");
    expect(focused()).toBe("Jobs");
    await page.press("{Escape}");
    expect([list(), focused()]).toEqual([null, "More"]);
    await page.press("{Enter}{ArrowDown}{Enter}");
    expect([page.hash(), list(), focused()]).toEqual(["#/memory", null, "More"]);
    // Tabbing out of it shuts it.
    await page.press("{Enter}");
    await page.user.tab({ shift: true });
    expect(focused()).toBe("More");
    expect(list()).toBeTruthy();
    await page.user.tab({ shift: true });
    expect([list(), focused()]).toEqual([null, "Chat"]);
  });
});

describe("a section's tabs", () => {
  const current = () => document.querySelector(".section-tabs [aria-current]")?.textContent;

  it("mark the one the address is in, by its longest name", async () => {
    page = await openPage();
    const { MemoryTabs } = await import("./Nav");
    location.hash = "#/memory/docs/12";
    await page.show(<MemoryTabs />);
    expect(current()).toBe("Docs");
    location.hash = "#/memory";
    page.store.useApp.setState({ unreadDocs: 3 });
    await page.pass();
    expect(current()).toBe("Decisions");
    expect(screen.getByRole("link", { name: /Docs/ }).textContent).toBe("Docs3");
  });

  it("stay put when you tap the one you're on, but leave a page inside it", async () => {
    page = await openPage();
    const { HistoryTabs } = await import("./Nav");
    location.hash = "#/history";
    await page.show(<HistoryTabs />);
    const tap = () => fireEvent.click(screen.getByRole("link", { name: "Timeline" }));
    expect(tap()).toBe(false);
    location.hash = "#/history/x";
    expect(tap()).toBe(true);
  });

  it("mark the one the page names when the address doesn't", async () => {
    page = await openPage();
    const { HISTORY_TABS, SectionTabs } = await import("./Nav");
    location.hash = "#/s/1";
    await page.show(<SectionTabs tabs={HISTORY_TABS} label="History" at="#/history/reports" />);
    expect(current()).toBe("Reports");
  });

  it("scroll the current one into sight, and say which ends are cut", async () => {
    page = await openPage();
    const { MemoryTabs } = await import("./Nav");
    // Nothing is laid out here: a 350px row of eight 100px tabs.
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(350);
    vi.spyOn(HTMLElement.prototype, "scrollWidth", "get").mockReturnValue(800);
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      const row = this.closest(".section-tabs");
      if (!row || row === this) return new DOMRect(0, 0, 350, 30);
      return new DOMRect([...row.children].indexOf(this) * 100 - row.scrollLeft, 0, 100, 30);
    });
    const row = () => document.querySelector<HTMLElement>(".section-tabs")!;
    location.hash = "#/memory/docs";
    await page.show(<MemoryTabs />);
    expect(row().scrollLeft).toBe(475);
    row().scrollLeft = 450;
    fireEvent.scroll(row());
    expect(row().dataset.cut).toBe("left");
    row().scrollLeft = 200;
    fireEvent.scroll(row());
    expect(row().dataset.cut).toBe("both");
    row().scrollLeft = 0;
    fireEvent.scroll(row());
    expect(row().dataset.cut).toBe("right");
  });

  it("count the features and sessions watched", async () => {
    page = await openPage({ box: true });
    page.home.answers.list = { t: "sessions", sessions: [agent(1, { board: 1 })] };
    page.box.answers.list = { t: "sessions", sessions: [agent(1, { board: 2 })] };
    await page.pass(5_000);
    const { BacklogTabs, HomeTabs } = await import("./Nav");
    await page.show(<HomeTabs at="#/" />);
    expect([screen.getAllByRole("link").map((a) => a.textContent), current()]).toEqual([["Sessions", "Watch2"], "Sessions"]);
    await page.turn(<BacklogTabs features={4} at="#/work/features" />);
    expect([screen.getAllByRole("link").map((a) => a.textContent), current()]).toEqual([["Board", "Features4"], "Features4"]);
  });
});

describe("the palette", () => {
  const closed = vi.fn();
  const sheet = vi.fn();
  const open = async () => {
    closed.mockClear();
    sheet.mockClear();
    page = await openPage({ box: true });
    page.home.answers.list = { t: "sessions", sessions: [agent(1, { name: "login" })] };
    page.box.answers.list = { t: "sessions", sessions: [agent(1, { name: "faraway" })] };
    page.home.answers.docs = { t: "docs", docs: [{ id: 3, key: "3", title: "Pairing plan", kind: "plan", repo: "/r/api", path: "x.md" }], unread: 0 };
    await page.pass(5_000);
    await page.push(page.home, { t: "items", items: [item(4, { title: "Fix the lock", kind: "bug", status: "proposed", by: "claude", project: "/r/api" })] });
    await page.push(page.home, { t: "proposals", items: [decision] });
    const { Palette } = await import("./Palette");
    await page.show(<><button>before</button></>);
    screen.getByRole("button", { name: "before" }).focus();
    await page.turn(<><button>before</button><Palette onClose={closed} onShortcuts={sheet} /></>);
  };
  const box = () => screen.getByRole<HTMLInputElement>("combobox");
  const options = () => screen.queryAllByRole("option").map((o) => o.querySelector(".palette-label")!.textContent);
  const picked = () => screen.getByRole("option", { selected: true }).querySelector(".palette-label")!.textContent;
  const find = async (words: string) => page.fill(box(), words);

  it("finds sessions, pages, docs, items and actions by typing", async () => {
    await open();
    expect(document.activeElement).toBe(box());
    expect(options()[0]).toBe("New session");
    for (const [words, label, hash] of [
      ["login", "login", "#/s/1"], ["faraway", "faraway", "#/s/1@box"], ["connections", "Settings: Connections", "#/settings/connections"],
      ["pairing plan", "Pairing plan", "#/memory/docs/3"], ["#4 fix", "#4 Fix the lock", "#/backlog/4"],
    ]) {
      await find(words);
      expect(options()).toContain(label);
      await page.user.click(screen.getAllByRole("option").find((o) => o.querySelector(".palette-label")!.textContent === label)!);
      expect(page.hash()).toBe(hash);
    }
    expect(closed).toHaveBeenCalled();
    await find("zzqqxx");
    expect(page.text()).toContain("Nothing matches “zzqqxx”");
    closed.mockClear();
    await page.press("{ArrowDown}{Enter}");
    expect(closed).not.toHaveBeenCalled();
  });

  it("goes by the arrows, round the ends, and by the pointer", async () => {
    await open();
    const all = options();
    await page.press("{ArrowUp}");
    expect(picked()).toBe(all.at(-1));
    await page.press("{ArrowDown}{ArrowDown}");
    expect(picked()).toBe(all[1]);
    await page.user.hover(screen.getAllByRole("option")[3]);
    expect(picked()).toBe(all[3]);
    expect(box().getAttribute("aria-activedescendant")).toBe(screen.getByRole("option", { selected: true }).id);
    await find("new");
    expect(picked()).toBe(options()[0]);
  });

  it("keeps the row picked when more arrive above it", async () => {
    await open();
    await find("accept");
    const was = picked();
    await page.push(page.home, { t: "proposals", items: [{ ...decision, id: 6, title: "Another" }, decision] });
    expect(picked()).toBe(was);
  });

  it("leaves the Enter that picks an input method's word to the keyboard (#680)", async () => {
    await open();
    await find("login");
    pickWord(box());
    await page.pass();
    expect(closed).not.toHaveBeenCalled();
  });

  it("runs actions: the sheet, the orchestrator, a look, accepting", async () => {
    await open();
    const choose = async (words: string) => (await find(words), await page.press("{Enter}"));
    await choose("keyboard shortcuts");
    expect(sheet).toHaveBeenCalled();
    page.home.answers.supervisor_session = { t: "session", info: { id: 9 } };
    await choose("open the orchestrator");
    expect(page.hash()).toBe("#/s/9");
    await choose("theme: nord");
    expect(document.documentElement.dataset.theme).toBe("nord");
    await choose("accept bug fix the lock");
    expect(page.toast()).toContain("#4");
    await choose("accept decision tabs");
    expect(page.toast()).toMatch(/Accepted/i);
  });

  it("closes when the page moves, or with a click outside, and gives the keys back", async () => {
    await open();
    const dialog = screen.getByRole("dialog");
    await page.user.pointer([{ keys: "[MouseLeft>]", target: box() }, { keys: "[/MouseLeft]", target: dialog }]);
    expect(closed).not.toHaveBeenCalled();
    await page.user.click(dialog);
    expect(closed).toHaveBeenCalledTimes(1);
    window.dispatchEvent(new Event("hashchange"));
    expect(closed).toHaveBeenCalledTimes(2);
    await page.turn(<><button>before</button></>);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "before" }));
  });
});

describe("the shortcuts sheet", () => {
  it("lists this page's keys, then everywhere's, and closes as the palette does", async () => {
    page = await openPage();
    const closed = vi.fn();
    const { Shortcuts } = await import("./Shortcuts");
    await page.show(<><button>before</button></>);
    screen.getByRole("button").focus();
    await page.turn(<><button>before</button><Shortcuts page="inbox" onClose={closed} /></>);
    (document.activeElement as HTMLElement).blur();
    const sections = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(sections.length).toBeGreaterThan(1);
    expect(document.querySelectorAll("kbd").length).toBeGreaterThan(10);
    expect(page.text()).toContain("or");
    const dialog = screen.getByRole("dialog", { name: "Keyboard shortcuts" });
    await page.user.pointer([{ keys: "[MouseLeft>]", target: screen.getByRole("heading", { level: 2 }) }, { keys: "[/MouseLeft]", target: dialog }]);
    expect(closed).not.toHaveBeenCalled();
    await page.user.click(dialog);
    window.dispatchEvent(new Event("hashchange"));
    expect(closed).toHaveBeenCalledTimes(2);
    await page.turn(<><button>before</button></>);
    expect(document.activeElement).toBe(screen.getByText("before"));
  });
});

describe("a toast", () => {
  const box = () => screen.getByRole("status");
  const shown = () => box().className.includes("show");
  const show = async () => {
    page = await openPage();
    const { Toast } = await import("./Toast");
    await page.show(<Toast />);
    return Toast;
  };

  it("says its words for a moment, from when it was raised", async () => {
    const Toast = await show();
    expect(box().textContent).toBe("");
    page.store.toast("Saved");
    await page.pass();
    expect([box().textContent, shown()]).toEqual(["Saved", true]);
    await page.pass(2_000);
    // Another page's toast doesn't start it over.
    await page.turn(<Toast key="again" />);
    expect(shown()).toBe(true);
    await page.pass(600);
    expect(shown()).toBe(false);
    await page.turn(<Toast key="third" />);
    expect(shown()).toBe(false);
  });

  it("offers what can be done, longer, and goes once it is", async () => {
    await show();
    const undo = vi.fn();
    page.store.toast("Dropped #4", { label: "Undo", run: undo });
    await page.pass(3_000);
    expect(shown()).toBe(true);
    await page.click("Undo");
    expect(undo).toHaveBeenCalledTimes(1);
    expect(shown()).toBe(false);
    expect(within(box()).queryByRole("button")).toBeNull();
  });

  it("opens what it's about, or takes one of several answers", async () => {
    await show();
    const did: string[] = [];
    page.store.useApp.setState({ toast: { text: "claude filed #9", at: Date.now(), open: () => did.push("open"), actions: [{ label: "Accept", run: () => did.push("accept") }, { label: "Decline", run: () => did.push("decline") }] } as never });
    await page.pass();
    await page.click("Decline");
    page.store.useApp.setState((s) => ({ toast: { ...s.toast!, at: Date.now() } }));
    await page.pass();
    await page.click("claude filed #9");
    expect(did).toEqual(["decline", "open"]);
    expect(shown()).toBe(false);
    page.store.useApp.setState({ toast: { text: "Read this", at: Date.now(), ms: 9_000 } as never });
    await page.pass(8_000);
    expect(shown()).toBe(true);
  });
});

describe("out of reach", () => {
  it("a banner says so and tries now", async () => {
    page = await openPage();
    const { OfflineBanner } = await import("./states");
    await page.show(<OfflineBanner />);
    expect(page.text()).toBe("");
    page.store.useApp.setState({ status: "offline" });
    await page.pass();
    expect(page.text()).toContain("You're offline.");
    page.store.useApp.setState({ status: "open" });
    await page.drop(page.home);
    expect(page.text()).toContain("Lost the daemon. Reconnecting…");
    const was = page.home.socket;
    await page.click("Retry now");
    await page.pass(100);
    expect(page.home.socket).not.toBe(was);
    expect(page.text()).toBe("");
  });

  it("a failed load says why in plain words, and reconnects as it retries", async () => {
    page = await openPage();
    const { ErrorState } = await import("./states");
    let done = () => {};
    const retry = vi.fn(() => new Promise<void>((r) => (done = r)));
    await page.show(<ErrorState what="the docs" why="not connected" onRetry={retry} />);
    expect(page.text()).toContain("Couldn't load the docsValkyrie isn't reachable right now.");
    await page.turn(<ErrorState what="the docs" why="no reply" onRetry={retry} />);
    expect(page.text()).toContain("The daemon didn't answer in time.");
    await page.drop(page.home);
    const was = page.home.socket;
    await page.click("Retry");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Retrying…" }).disabled).toBe(true);
    await page.pass(100);
    expect(page.home.socket).not.toBe(was);
    done();
    await page.pass();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });

  it("the pill names the connection, and reloads for a newer app", async () => {
    page = await openPage();
    const { ConnectionPill } = await import("./bits");
    await page.show(<ConnectionPill />);
    expect(page.text()).toBe("live");
    page.store.useApp.setState({ status: "outdated" });
    await page.pass();
    expect(screen.getByTitle(/different protocols/).textContent).toBe("update valk");
    const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
    page.store.useApp.setState({ status: "updated" });
    await page.pass();
    await page.click("reload");
    expect(reload).toHaveBeenCalled();
  });
});
