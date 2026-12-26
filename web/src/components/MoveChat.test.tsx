// @vitest-environment happy-dom
// Moving a chat to a project: the repo, the summary it starts on, and Start.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, NOON, openPage, screen, within, type Page } from "../screen.testkit";

let page: Page;
const closed = vi.fn();
const repos = (...paths: string[]) => ({ t: "repos", list: { repos: paths.map((path) => ({ path, label: path, last_ms: NOON, added: false })), folders: [], hidden: [], profiles: [] } });
async function open({ paths = ["/home/u/api", "/home/u/web"], draft = { t: "move_draft", summary: "Build the pairing screen." } as object | Error, holding = false } = {}) {
  closed.mockClear();
  page = await openPage();
  page.home.answers.repos = repos(...paths);
  page.home.answers.draft_move = draft;
  await page.pass(5_000);
  const { MoveChatDialog } = await import("./MoveChat");
  await page.show(<button>before</button>);
  screen.getByRole("button", { name: "before" }).focus();
  page.home.holding = holding;
  await page.turn(<><button>before</button><MoveChatDialog chat={agent(3) as never} onClose={closed} /></>);
}
const summary = () => screen.queryByRole<HTMLTextAreaElement>("textbox");
const start = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Start/ });
const picked = () => screen.getByRole("option", { selected: true, name: /~/ }).textContent;
const sent = () => page.home.got("move_chat").at(-1);

afterEach(closePage);

describe("moving a chat", () => {
  it("starts in the repo picked, on the summary its agent wrote and you edited", async () => {
    await open();
    expect(page.home.got("draft_move")).toMatchObject([{ session: 3 }]);
    expect(summary()!.value).toBe("Build the pairing screen.");
    expect(picked()).toBe("api~/api");
    await page.click(/^web/, "option");
    await page.fill(summary()!, "Build it here.");
    page.home.answers.move_chat = { t: "session", info: { id: 12 } };
    page.home.holding = true;
    await page.click("Start in web");
    expect(start().disabled).toBe(true);
    expect(start().textContent).toBe("Starting…");
    page.home.release();
    await page.pass();
    expect(sent()).toMatchObject({ session: 3, cwd: "/home/u/web", agent: "claude", profile: null, summary: "Build it here.", transcript: true });
    expect(closed).toHaveBeenCalled();
    expect(page.hash()).toBe("#/s/12");
    // Remembered, for the next session started there.
    const { rememberedRan, lastRepo } = await import("./Composer");
    expect([lastRepo(), rememberedRan()["/home/u/web"]?.agent]).toEqual(["/home/u/web", "claude"]);
  });

  it("takes the agent, the steering and no transcript when you say so", async () => {
    await open();
    const [who, steering] = screen.getAllByRole<HTMLSelectElement>("combobox");
    await page.user.selectOptions(who, within(who).getByRole("option", { name: /codex/i }));
    const other = [...steering.options].find((o) => o.value !== steering.value)!;
    await page.user.selectOptions(steering, other);
    await page.user.click(screen.getByRole("checkbox"));
    page.home.answers.move_chat = new Error("no codex");
    await page.click("Start in api");
    expect(sent()).toMatchObject({ agent: "codex", profile: other.value, transcript: false });
    expect(page.toast()).toBe("Couldn't move the chat: no codex");
    expect(closed).not.toHaveBeenCalled();
    expect(start().disabled).toBe(false);
    // Another repo's own come back.
    await page.click(/^web/, "option");
    page.home.answers.move_chat = new Error("no");
    await page.click("Start in web");
    expect(sent()).toMatchObject({ agent: "claude", profile: null });
  });

  it("waits for the summary, or has you write one", async () => {
    await open({ holding: true });
    expect(screen.getByRole("status").textContent).toContain("claude is writing the summary…");
    expect(start().disabled).toBe(true);
    page.home.answers.draft_move = new Error("it's busy");
    page.home.release();
    await page.pass();
    expect(page.text()).toContain("No summary: it's busy. Write one here.");
    expect(start().disabled).toBe(true);
    await page.fill(summary()!, "Mine.");
    expect(start().disabled).toBe(false);
  });

  it("says when the summary is only the last reply", async () => {
    await open({ draft: { t: "move_draft", summary: "Done.", fallback: "it's busy" } });
    expect(page.text()).toContain("couldn't write one (it's busy), so this is its last reply.");
  });

  it("goes by keys", async () => {
    await open();
    screen.getByRole("option", { name: /^api/ }).focus();
    await page.press("k");
    expect(picked()).toBe("api~/api");
    await page.press("jj");
    expect(picked()).toBe("web~/web");
    await page.press("{ArrowUp}{ArrowDown}");
    expect(picked()).toBe("web~/web");
    page.home.answers.move_chat = new Error("no");
    await page.press("{Enter}");
    expect(sent()).toMatchObject({ cwd: "/home/u/web" });
    // In the summary, keys are words; Ctrl+Enter starts.
    await page.user.click(summary()!);
    await page.press("j{Enter}");
    expect(page.home.got("move_chat")).toHaveLength(1);
    expect(picked()).toBe("web~/web");
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("move_chat")).toHaveLength(2);
  });

  it("closes with Cancel or a click outside, and gives the keys back", async () => {
    await open();
    await page.click("Cancel");
    const dialog = screen.getByRole("dialog");
    await page.user.pointer([{ keys: "[MouseLeft>]", target: summary()! }, { keys: "[/MouseLeft]", target: dialog }]);
    expect(closed).toHaveBeenCalledTimes(1);
    await page.user.click(dialog);
    expect(closed).toHaveBeenCalledTimes(2);
    await page.turn(<><button>before</button></>);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "before" }));
    expect(page.home.got("move_chat")).toEqual([]);
  });

  it("has nowhere to go with no repos", async () => {
    await open({ paths: [] });
    expect(page.text()).toContain("No repos yet");
    expect(start().disabled).toBe(true);
    expect(start().textContent).toBe("Start in a repo");
    screen.getByRole("checkbox").blur();
    await page.press("j{Enter}");
    expect(page.home.got("move_chat")).toEqual([]);
  });
});
