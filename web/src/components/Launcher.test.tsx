// @vitest-environment happy-dom
// The launcher, a phone's New session page: picking an agent and a folder, and
// what the daemon is asked to start.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { closePage, openPage, screen, within, type Page } from "../screen.testkit";
import { expand, shortLabel } from "./Launcher";

const place = (path: string, more: object = {}) => ({ path, label: path.replace("/home/u", "~"), git: true, ...more });
const PLACES = {
  home: "/home/u",
  shell: "/usr/bin/fish",
  recent: ["api", "web", "infra", "docs", "tools", "old"].map((n) => place(`/home/u/repos/${n}`)),
};
const LIST = {
  repos: [{ path: "/home/u/repos/valk", label: "~/repos/valk", added: false }],
  folders: [{ path: "/home/u/repos", label: "~/repos" }],
  hidden: [{ path: "/home/u/repos/secret", label: "~/repos/secret" }],
  profiles: [{ path: "/home/u/repos/api", label: "~/repos/api", profile: "lean" }],
};

let page: Page;
const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name);
const start = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Start (?!the)|^Starting/ });
const edits = () => page.home.got("repo_edit").map((m) => m.edit);

async function launcher(ready?: (p: Page) => void) {
  page = await openPage({ size: "phone" });
  page.http["/api/places"] = { body: PLACES };
  page.home.answers.repos = { t: "repos", list: LIST };
  page.home.answers.repo_edit = { t: "repos", list: LIST };
  page.home.answers.spawn = { t: "session", info: { id: 12 } };
  ready?.(page);
  const { Launcher } = await import("./Launcher");
  await page.show(<Launcher />);
}

afterEach(closePage);

it("goes back to where you came from, or home", async () => {
  await launcher();
  location.hash = "#/new";
  let backs = 0;
  Object.defineProperty(history, "back", { configurable: true, value: () => backs++ });
  const length = (n: number) => Object.defineProperty(history, "length", { configurable: true, value: n });
  try {
    length(2);
    await page.click("Back");
    expect([backs, page.hash()]).toEqual([1, "#/new"]);
    length(1);
    await page.click("Back");
    expect([backs, page.hash()]).toEqual([1, "#/"]);
  } finally {
    delete (history as Partial<History>).back;
    delete (history as { length?: number }).length;
  }
});

describe("starting a session", () => {
  beforeEach(() => launcher());

  it("offers the last folder you worked in, and starts Claude there", async () => {
    expect(field("Folder").value).toBe("~/repos/api");
    expect(start().textContent).toBe("Start Claude Code in ~/repos/api");
    await page.user.click(start());
    expect(page.home.got("spawn")[0].spec).toMatchObject({ command: ["claude"], cwd: "/home/u/repos/api", name: null, worktree: null });
    expect(page.hash()).toBe("#/s/12");
  });

  it.each([
    ["Claude Code", ["claude", "fix it"]],
    ["Codex", ["codex", "fix it"]],
    ["Pi", ["pi", "fix it"]],
    ["Copilot", ["copilot", "-i", "fix it"]],
  ])("hands %s the first message on its command line", async (label, command) => {
    await page.click(label, "radio");
    expect(screen.getByRole("radio", { name: label }).getAttribute("aria-checked")).toBe("true");
    await page.fill(field("First message"), "  fix it ");
    await page.user.click(start());
    expect(page.home.got("spawn")[0].spec).toMatchObject({ command });
  });

  it("starts your own shell, which takes no message", async () => {
    await page.click("Shell", "radio");
    expect(screen.queryByLabelText("First message")).toBeNull();
    await page.user.click(start());
    expect(page.home.got("spawn")[0].spec).toMatchObject({ command: ["/usr/bin/fish"] });
  });

  it("gives it the name and the worktree you asked for", async () => {
    await page.fill(field("Name"), " login ");
    await page.user.click(screen.getByRole("checkbox", { name: /Own worktree/ }));
    expect(field("Name").placeholder).toBe("Also its branch");
    await page.user.click(start());
    expect(page.home.got("spawn")[0].spec).toMatchObject({ name: "login", worktree: "" });
  });

  it("takes a folder typed with ~, and remembers it and the agent", async () => {
    await page.click("Codex", "radio");
    await page.fill(field("Folder"), "~/new");
    await page.user.click(start());
    expect(page.home.got("spawn")[0].spec).toMatchObject({ cwd: "/home/u/new" });
    expect(JSON.parse(page.local.getItem("valk.launch")!)).toEqual({ agent: "codex", folder: "/home/u/new" });
  });

  it("starts with Ctrl+Enter from the message", async () => {
    await page.user.click(field("First message"));
    await page.press("go{Control>}{Enter}{/Control}");
    expect(page.home.got("spawn")[0].spec).toMatchObject({ command: ["claude", "go"] });
  });

  it("starts once, however often it's pressed", async () => {
    page.home.holding = true;
    await page.user.click(start());
    expect(start().textContent).toBe("Starting…");
    expect(start().disabled).toBe(true);
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("spawn")).toHaveLength(1);
  });

  it("says why it couldn't, and lets you try again", async () => {
    page.home.answers.spawn = new Error("no such folder");
    await page.user.click(start());
    expect(page.toast()).toBe("Couldn't start: no such folder");
    expect(start().disabled).toBe(false);
    expect(page.hash()).toBe("");
  });

  it("can't start without a folder, or without a connection", async () => {
    await page.fill(field("Folder"), " ");
    expect(start().disabled).toBe(true);
    await page.fill(field("Folder"), "/srv");
    expect(start().disabled).toBe(false);
    await page.drop(page.home);
    expect(start().disabled).toBe(true);
  });
});

describe("picking a folder", () => {
  beforeEach(() => launcher());

  it("lists five you work in, and the rest when asked", async () => {
    expect(screen.queryByText("~/repos/old")).toBeNull();
    await page.click("1 more");
    await page.click(/repos\/old/);
    expect(field("Folder").value).toBe("~/repos/old");
  });

  it("offers a repository, and can stop offering it", async () => {
    await page.click(/^~\/repos\/valk/);
    expect(field("Folder").value).toBe("~/repos/valk");
    await page.click("Hide ~/repos/valk");
    expect(edits()).toEqual([{ do: "hide", path: "/home/u/repos/valk" }]);
  });

  it("walks the folders of the machine", async () => {
    const at = (path: string, body: object) => (page.http[`/api/dirs?path=${encodeURIComponent(path)}`] = { body });
    at("/home/u/repos/api", { ...place("/home/u/repos/api"), parent: "/home/u/repos", dirs: [] });
    at("/home/u/repos", { ...place("/home/u/repos", { git: false }), parent: "/home/u", dirs: [place("/home/u/repos/api"), place("/home/u/repos/plain", { git: false })] });
    at("/home/u/repos/plain", { ...place("/home/u/repos/plain", { git: false }), parent: null, dirs: [] });

    await page.click(/^Browse from/);
    expect(page.text()).toContain("No folders here.");
    await page.click("Add ~/repos/api to repos");
    await page.click("..");
    // Scanned already, so it isn't offered again.
    expect(screen.queryByRole("button", { name: /^Find repos in/ })).toBeNull();
    await page.click("plain");
    expect(screen.queryByRole("button", { name: ".." })).toBeNull();
    await page.click("Find repos in ~/repos/plain");
    expect(edits()).toEqual([
      { do: "add", path: "/home/u/repos/api" },
      { do: "scan", path: "/home/u/repos/plain" },
    ]);
    await page.click("Use ~/repos/plain");
    expect(field("Folder").value).toBe("~/repos/plain");
    expect(screen.queryByText("No folders here.")).toBeNull();
  });

  it("doesn't offer to add a repository it has", async () => {
    const at = "/home/u/repos/api";
    page.http[`/api/dirs?path=${encodeURIComponent(at)}`] = { body: { ...place("/home/u/repos/valk"), parent: null, dirs: [] } };
    await page.click(/^Browse from/);
    expect(screen.getByRole("button", { name: /^Use ~\/repos\/valk/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Add/ })).toBeNull();
  });

  it("goes back to the list with Done, leaving the folder as it was", async () => {
    page.http[`/api/dirs?path=${encodeURIComponent("/home/u/repos/api")}`] = { body: { ...place("/home/u/repos/api"), parent: null, dirs: [] } };
    await page.click(/^Browse from/);
    await page.click("Done");
    expect(field("Folder").value).toBe("~/repos/api");
    expect(page.text()).toContain("Open in sessions");
  });

  it("says why a folder won't open", async () => {
    page.http[`/api/dirs?path=${encodeURIComponent("/home/u/repos/api")}`] = { status: 403, body: "permission denied" };
    await page.click(/^Browse from/);
    expect(page.toast()).toBe("Can't open /home/u/repos/api: permission denied");
  });

  it("shows where the repositories come from, to stop or bring back", async () => {
    await page.click("Finding repos in 1 folder, 1 hidden");
    await page.click("Stop looking in ~/repos");
    await page.click("Show");
    expect(edits()).toEqual([
      { do: "unscan", path: "/home/u/repos" },
      { do: "unhide", path: "/home/u/repos/secret" },
    ]);
  });

  it("says why an edit was refused", async () => {
    page.home.answers.repo_edit = new Error("not a git repository");
    await page.click("Hide ~/repos/valk");
    expect(page.toast()).toBe("not a git repository");
  });
});

describe("what a folder's sessions are told", () => {
  it("shows its steering, and changes it", async () => {
    await launcher();
    const steering = screen.getByLabelText<HTMLSelectElement>("Steering for this folder");
    expect(steering.value).toBe("lean");
    await page.user.selectOptions(steering, "none");
    expect(edits()).toEqual([{ do: "profile", path: "/home/u/repos/api", profile: "none" }]);
  });

  it("says when a worktree takes its repository's", async () => {
    await launcher((p) => {
      p.http["/api/places"] = { body: { ...PLACES, recent: [place("/home/u/api-login", { main: "/home/u/repos/api" })] } };
    });
    expect(screen.getByLabelText<HTMLSelectElement>("Steering for this folder").value).toBe("lean");
    expect(page.text()).toContain("From ~/repos/api, this worktree's repo");
  });

  it("keeps a worktree back on full steering (#515)", async () => {
    const path = "/home/u/api-login";
    await launcher((p) => {
      p.http["/api/places"] = { body: { ...PLACES, recent: [place(path, { main: "/home/u/repos/api", worktree: path })] } };
    });
    const steering = screen.getByLabelText<HTMLSelectElement>("Steering for this folder");
    expect(steering.value).toBe("lean");
    const profiles = [...LIST.profiles, { path, label: "~/api-login", profile: "full" }];
    page.home.answers.repos = { t: "repos", list: { ...LIST, profiles } };
    await page.user.selectOptions(steering, "full");
    expect(edits()).toEqual([{ do: "profile", path, profile: "full" }]);
    expect(steering.value).toBe("full");
    expect(page.text()).not.toContain("this worktree's repo");
  });
});

describe("what it opens on", () => {
  it("is what you started last", async () => {
    await launcher((p) => p.local.setItem("valk.launch", JSON.stringify({ agent: "pi", folder: "/srv/app" })));
    expect(start().textContent).toBe("Start Pi in /srv/app");
  });

  it("is Claude when what was kept doesn't read", async () => {
    await launcher((p) => p.local.setItem("valk.launch", "{"));
    expect(start().textContent).toBe("Start Claude Code in ~/repos/api");
  });

  it("is your home folder when nothing has run yet, with no lists to pick from", async () => {
    await launcher((p) => {
      p.http["/api/places"] = { body: { ...PLACES, recent: [] } };
      p.home.answers.repos = { t: "repos", list: { repos: [], folders: [], hidden: [] } };
    });
    expect(field("Folder").value).toBe("~");
    expect(page.text()).not.toContain("Open in sessions");
    await page.click("Finding repos in 0 folders");
    expect(page.text()).toContain('No folders. Browse to one and pick "Find repos in" it.');
  });

  it("says so when the folders can't be listed, and can't start", async () => {
    await launcher((p) => (p.http["/api/places"] = { status: 500, body: "disk gone" }));
    expect(page.toast()).toBe("Can't list folders: disk gone");
    expect(start().disabled).toBe(true);
  });

  it("shows how much of the plan is left, for the agent it's about", async () => {
    await launcher();
    await page.push(page.home, { t: "quota", quota: { at: Date.now(), limits: [{ name: "five_hour", used: 40, resets_at: null }] } });
    const quota = () => screen.queryByRole("region", { name: "Claude quota" });
    expect(within(quota()!).getByText("40%")).toBeTruthy();
    await page.click("Codex", "radio");
    expect(quota()).toBeNull();
  });
});

it("reads and writes ~ for your home folder", () => {
  expect(shortLabel("/home/u", "/home/u")).toBe("~");
  expect(shortLabel("/home/u2/x", "/home/u")).toBe("/home/u2/x");
  expect(expand(" ~ ", "/home/u")).toBe("/home/u");
  expect(expand("/srv", "/home/u")).toBe("/srv");
});
