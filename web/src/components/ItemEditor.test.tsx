// @vitest-environment happy-dom
// Writing a backlog item down, and changing one.
import { afterEach, describe, expect, it, vi } from "vitest";
import { agent, closePage, fireEvent, NOON, openPage, screen, within, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

const S = NOON / 1000;
const it_ = (id: number, title: string, more: object = {}) => item(id, { title, kind: "bug", project: "/r/api", created: S - id, updated: S - 60, boot: 1, body: "", ...more });
const ITEMS = [it_(1, "Login loops", { body: "Every time.", priority: "p1" }), it_(2, "Pairing", { kind: "feature" }), it_(3, "Codes", { parent: 2, blocked_by: [1] }), it_(4, "Shut", { status: "shipped" }), it_(5, "Web one", { project: "/r/web" })];

let page: Page;
const home = () => page.home;
interface Setup { id?: number | null; host?: string; items?: object[]; sessions?: object[]; keep?: Record<string, string>; box?: boolean }
async function open({ id = null, host = "", items = ITEMS, sessions = [], keep = {}, box }: Setup = {}) {
  page = await openPage({ size: "desktop", box });
  page.home.answers.list = { t: "sessions", sessions };
  await page.pass(5_000);
  await page.push(page.home, { t: "items", items });
  page.home.answers.repos = { t: "repos", list: { repos: ["/r/api", "/r/web"].map((path) => ({ path, label: path, last_ms: NOON, added: false })), folders: [], hidden: [] } };
  page.home.answers.add_item = { t: "item", item: it_(9, "New") };
  page.home.answers.launch_item = { t: "session", info: agent(30) };
  page.store.useApp.setState({ boot: 1 });
  for (const [k, v] of Object.entries(keep)) page.local.setItem(k, v);
  const { ItemEditor } = await import("./Backlog");
  await page.show(<ItemEditor id={id} host={host} />);
}
const field = (name: string | RegExp) => screen.getByRole<HTMLInputElement>("textbox", { name });
const what = () => field(/What is it/);
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const repo = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Repository" });
const chosen = (group: string) => within(screen.getByRole("radiogroup", { name: group })).getByRole("radio", { checked: true }).textContent;
const added = () => home().got("add_item").map((m) => m.item);
const changes = () => home().got("change_item").map(({ id, change }) => [id, change]);
const settle = () => page.pass(12_000);

afterEach(() => {
  closePage();
  vi.restoreAllMocks();
});

describe("writing one down", () => {
  it("takes the text, kind, priority, repository and what it goes with", async () => {
    await open();
    expect(document.activeElement).toBe(what());
    expect(button("Save").disabled).toBe(true);
    await page.fill(what(), "Tabs jump\nWhen I scroll");
    // Nowhere to start an agent yet.
    expect(button("Save & launch").disabled).toBe(true);
    await page.click("feature", "radio");
    await page.click("p1", "radio");
    await page.user.selectOptions(repo(), "/r/api");
    await page.fill(field("Comes after"), "#1, 3");
    await page.fill(field("Piece of"), "2");
    expect(page.local.getItem("valk.backlog.draft")).toBe("Tabs jump\nWhen I scroll");
    await page.click("Save");
    expect(added()).toEqual([{ title: "", body: "Tabs jump\nWhen I scroll", kind: "feature", cwd: "/r/api", attachments: [], priority: "p1", blocked_by: [1, 3], parent: 2 }]);
    expect(page.hash()).toBe("#/backlog");
    expect(page.local.getItem("valk.backlog.folder")).toBe("/r/api");
    expect(page.local.getItem("valk.backlog.draft")).toBeNull();
  });

  it("starts from the unsent draft, and what the board shows", async () => {
    await open({ keep: { "valk.backlog.draft": "half a thought", "valk.backlog.kind": "chore", "valk.backlog.repo": "/r/web", "valk.backlog.folder": "/r/api" } });
    expect(what().value).toBe("half a thought");
    expect(chosen("Kind")).toBe("chore");
    expect(chosen("Priority")).toBe("p2");
    expect(repo().value).toBe("/r/web");
  });

  it("wants item numbers of that repository", async () => {
    await open({ keep: { "valk.backlog.folder": "/r/api" } });
    await page.fill(what(), "x");
    for (const wrong of ["#5", "soon", "#99"]) {
      await page.fill(field("Comes after"), wrong);
      await page.click("Save");
      expect(page.toast()).toContain("Comes after: item numbers in this repository");
    }
    await page.fill(field("Comes after"), "");
    await page.fill(field("Piece of"), "1 2");
    await page.click("Save");
    expect(page.toast()).toContain("Piece of: one item number");
    expect(added()).toEqual([]);
  });

  it("keeps what's typed when it's refused", async () => {
    await open();
    home().answers.add_item = new Error("disk full");
    await page.fill(what(), "Keep me");
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.toast()).toBe("disk full");
    expect(what().value).toBe("Keep me");
    expect(button("Save").disabled).toBe(false);
    expect(page.local.getItem("valk.backlog.draft")).toBe("Keep me");
  });

  it("can start an agent on it at once, asking first when it waits", async () => {
    await open({ keep: { "valk.backlog.folder": "/r/api", "valk.backlog.agent": "codex" } });
    await page.fill(what(), "Go");
    await page.fill(field("Comes after"), "1");
    await page.click("Save & launch");
    expect(added()).toEqual([]);
    await page.click("Start before #1?");
    expect(added()).toHaveLength(1);
    expect(home().got("launch_item")).toMatchObject([{ id: 9, agent: "codex" }]);
    expect(page.hash()).toBe("#/s/30");
  });
});

describe("its files", () => {
  const file = (name: string) => new File(["x"], name, { type: "text/plain" });
  const names = () => [...document.querySelectorAll(".attachment-name")].map((e) => e.textContent);

  it("come from the picker, the clipboard or a drop, and go with it", async () => {
    await open();
    page.http["/api/upload?name=log.txt"] = { body: { path: "/up/log.txt" } };
    page.http["/api/upload?name=b.txt"] = { body: { path: "/up/b.txt" } };
    page.http["/api/upload?name=c.txt"] = { body: { path: "/up/c.txt" } };
    page.http["/api/upload?name=bad.txt"] = { status: 413, body: { error: "too big" } };
    const input = document.querySelector<HTMLInputElement>("input[type=file]")!;
    const picked = vi.spyOn(input, "click").mockImplementation(() => {});
    await page.click("Screenshot or file");
    expect(picked).toHaveBeenCalled();
    fireEvent.change(input, { target: { files: [file("log.txt")] } });
    fireEvent.paste(what(), { clipboardData: { files: [file("b.txt")] } });
    fireEvent.drop(what(), { dataTransfer: { files: [file("c.txt"), file("bad.txt")] } });
    await page.pass(50);
    expect(names()).toEqual(["log.txt", "b.txt", "c.txt"]);
    expect(page.toast()).toContain("bad.txt: ");
    await page.click("Remove b.txt");
    await page.fill(what(), "With files");
    await page.click("Save");
    expect(added()).toMatchObject([{ attachments: ["/up/log.txt", "/up/c.txt"] }]);
  });

  it("are waited for before it's saved", async () => {
    await open();
    page.http["/api/upload?name=log.txt"] = { body: { path: "/up/log.txt" } };
    await page.fill(what(), "With a file");
    fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file("log.txt")] } });
    expect(button("Save").disabled).toBe(true);
    await page.pass(50);
    expect(button("Save").disabled).toBe(false);
  });

  it("leaves pasted and dropped text to the field", async () => {
    await open();
    expect(fireEvent.paste(what(), { clipboardData: { files: [] } })).toBe(true);
    expect(fireEvent.drop(what(), { dataTransfer: { files: [] } })).toBe(true);
    expect(fireEvent.dragOver(what(), { dataTransfer: { types: ["text/plain"] } })).toBe(true);
    expect(fireEvent.dragOver(what(), { dataTransfer: { types: ["Files"] } })).toBe(false);
  });
});

describe("changing one", () => {
  it("fills in what it is, and sends only what changed, once Undo's gone", async () => {
    await open({ id: 3 });
    expect(document.querySelector("h1")!.textContent).toBe("Edit #3");
    expect([field("Title").value, field("Comes after").value, field("Piece of").value, repo().value]).toEqual(["Codes", "#1", "#2", "/r/api"]);
    expect(screen.queryByRole("button", { name: "Screenshot or file" })).toBeNull();
    await page.fill(field("Title"), "Pair codes");
    await page.fill(field("Comes after"), "");
    await page.click("p0", "radio");
    await page.click("Save");
    expect(page.toast()).toBe("Saved #3");
    expect(page.hash()).toBe("#/backlog");
    expect(changes()).toEqual([]);
    await settle();
    expect(changes()).toEqual([[3, { do: "edit", title: "Pair codes", priority: "p0", blocked_by: [] }]]);
  });

  it("with nothing changed sends nothing, and no title can't be saved", async () => {
    await open({ id: 1 });
    await page.fill(field("Title"), " ");
    expect(button("Save").disabled).toBe(true);
    await page.fill(field("Title"), "Login loops");
    await page.click("Save");
    await settle();
    expect(changes()).toEqual([]);
    expect(page.hash()).toBe("#/backlog");
  });

  it("opened before the items came fills in when they do", async () => {
    await open({ id: 3, items: [] });
    expect(field("Title").value).toBe("");
    await page.push(home(), { t: "items", items: ITEMS });
    expect([field("Title").value, field("Comes after").value, field("Piece of").value]).toEqual(["Codes", "#1", "#2"]);
    // A later push leaves what you're typing.
    await page.fill(field("Title"), "Mine");
    await page.push(home(), { t: "items", items: ITEMS });
    expect(field("Title").value).toBe("Mine");
  });

  it("says when it changed elsewhere, and saves over it the second time", async () => {
    await open({ id: 1 });
    await page.fill(field("Title"), "Mine");
    await page.push(home(), { t: "items", items: [it_(1, "Theirs", { body: "Every time.", priority: "p1" })] });
    await page.click("Save");
    expect(page.toast()).toContain("#1's title changed elsewhere");
    expect(field("Title").value).toBe("Mine");
    await page.click("Save");
    await settle();
    expect(changes()).toEqual([[1, { do: "edit", title: "Mine" }]]);
  });

  it("opens again with an edit the daemon refused", async () => {
    await open({ id: 1 });
    home().answers.change_item = new Error("not now");
    await page.fill(field("Title"), "Mine");
    await page.click("Save");
    await settle();
    expect(page.toast()).toContain("not now");
    page.state().toast!.action!.run();
    const { ItemEditor } = await import("./Backlog");
    await page.show(<ItemEditor id={1} host="" />);
    expect(screen.getAllByRole<HTMLInputElement>("textbox", { name: "Title" }).at(-1)!.value).toBe("Mine");
  });

  it("saves, then starts an agent; not if the save's refused", async () => {
    await open({ id: 1 });
    home().answers.change_item = new Error("not now");
    await page.fill(field("Title"), "Mine");
    await page.click("Save & launch");
    expect(page.toast()).toBe("not now");
    expect(home().got("launch_item")).toEqual([]);
    home().answers.change_item = { t: "item", item: it_(1, "Mine") };
    await page.click("Save & launch");
    expect(home().got("launch_item")).toMatchObject([{ id: 1 }]);
    expect(page.hash()).toBe("#/s/30");
  });

  it("can move it to a repository, but not take one off", async () => {
    await open({ id: 1 });
    expect(within(repo()).queryByRole("option", { name: "Not sure yet" })).toBeNull();
    await page.user.selectOptions(repo(), "/r/web");
    await page.click("Save");
    await settle();
    expect(changes()).toEqual([[1, { do: "edit", cwd: "/r/web" }]]);
    closePage();
    await open({ id: 1, items: [it_(1, "Loose", { project: null })] });
    expect(within(repo()).getByRole("option", { name: "Not sure yet" })).toBeTruthy();
  });

  it("doesn't start a second agent, nor one on what's done", async () => {
    await open({ id: 1, items: [it_(1, "Busy", { sessions: [7] })], sessions: [agent(7)] });
    expect(button("Save & relaunch").disabled).toBe(true);
    closePage();
    await open({ id: 4 });
    expect(button("Save & launch").disabled).toBe(true);
    closePage();
    await open({ id: 1, items: [it_(1, "Checked out", { checkout: "/r/api-1" })] });
    expect(repo().disabled).toBe(true);
  });
});

it("on another machine goes to that machine", async () => {
  await open({ host: "box", box: true });
  page.box.answers.add_item = { t: "item", item: it_(1, "New") };
  expect(page.text()).toContain("on box");
  await page.fill(what(), "Over there");
  await page.click("Save");
  expect(page.box.got("add_item")).toHaveLength(1);
  expect(added()).toEqual([]);
});

it("goes back where you came from, or to the board", async () => {
  await open();
  const back = vi.spyOn(history, "back").mockImplementation(() => {});
  vi.spyOn(history, "length", "get").mockReturnValue(1);
  await page.click("Back");
  expect([back.mock.calls.length, page.hash()]).toEqual([0, "#/backlog"]);
  vi.spyOn(history, "length", "get").mockReturnValue(3);
  await page.click("Back");
  expect(back).toHaveBeenCalled();
});
