// @vitest-environment happy-dom
// The wiki: a repository's pages, reading one, and starting the agent that
// writes them.
import { afterEach, describe, expect, it } from "vitest";
import { closePage, NOON, openPage, screen, type Page } from "../screen.testkit";

const wikiPage = (slug: string, more: object = {}) => ({ slug, title: slug.toUpperCase(), summary: `about ${slug}`, scope: ["src/**"], stale: null, commit: null, ...more });
const repos = (...paths: string[]) => ({ t: "repos", list: { repos: paths.map((path) => ({ path, label: path, last_ms: NOON, added: false })), folders: [], hidden: [] } });

let page: Page;
interface Setup {
  box?: boolean;
  list?: object;
  pages?: object[] | Error;
  ready?: (p: Pick<Page, "local">) => void;
}
async function open({ box = false, list = repos("/r/api", "/r/web"), pages = [], ready }: Setup = {}, host = "") {
  page = await openPage({ box, ready });
  for (const d of [page.home, page.box]) {
    d.answers.repos = list;
    d.answers.wiki = pages instanceof Error ? pages : { t: "wiki", listing: { pages } };
  }
  await page.pass(5_000);
  if (host) page.store.pickHost(host);
  location.hash = "#/memory/wiki";
  const { WikiView } = await import("./Wiki");
  await page.show(<WikiView />);
}
const repo = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Repository" });
const title = () => screen.getByRole("heading", { level: 1 }).textContent;

afterEach(closePage);

describe("the wiki", () => {
  it("lists a repository's pages, the stale ones marked, and opens one", async () => {
    await open({ pages: [wikiPage("api"), wikiPage("db", { stale: "db.rs changed" }), wikiPage("ui", { summary: "" })] });
    expect(page.text()).toContain("3 pages, 1 stale");
    expect(page.text()).toContain("Stale: db.rs changed");
    expect(screen.getByRole("button", { name: /UI/ }).textContent).toContain("src/**");
    page.home.answers.wiki_page = { t: "wiki_page", page: wikiPage("db", { stale: "db.rs changed", commit: "abc1234", body: "# Tables", scope: [] }) };
    await page.click(/DB/);
    expect(page.home.got("wiki_page")).toEqual([{ t: "wiki_page", cwd: "/r/api", page: "db" }]);
    expect(title()).toBe("DB");
    expect(page.text()).toContain("Tables");
    expect(page.text()).toContain("abc1234covers no paths");
    expect(page.text()).toContain("Check it against the code");
    // Back is the list first, then Home.
    await page.press("{Escape}");
    expect(title()).toBe("Memory");
    await page.press("q");
    expect(page.hash()).toBe("#/");
  });

  it.each([
    ["machine", async () => (page.store.pickHost(""), await page.pass())],
    ["repository", async () => (await page.user.selectOptions(repo(), "/r/web"), await page.pass())],
  ])("drops a page that comes once you've picked another %s", async (_, away) => {
    await open({ box: true, pages: [wikiPage("api"), wikiPage("db")] }, "box");
    for (const answer of [{ t: "wiki_page", page: wikiPage("api", { body: "Theirs" }) }, new Error("gone")]) {
      page.box.answers.wiki_page = answer;
      page.box.holding = true;
      await page.click(/API/);
      await away();
      // The other's pages can be opened meanwhile.
      expect(page.text()).not.toContain("opening…");
      page.box.release();
      await page.pass();
      expect(title()).toBe("Memory");
      expect(page.text()).not.toContain("Theirs");
      expect(page.toast()).toBeUndefined();
      page.store.pickHost("box");
      await page.user.selectOptions(repo(), "/r/api");
      await page.pass();
    }
  });

  it("reads a page that isn't stale without a warning, and one at a time", async () => {
    await open({ pages: [wikiPage("api"), wikiPage("db")] });
    page.home.answers.wiki_page = { t: "wiki_page", page: wikiPage("api", { body: "x" }) };
    page.home.holding = true;
    await page.click(/API/);
    expect(page.text()).toContain("opening…");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /DB/ }).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.text()).toContain("covers src/**");
    expect(page.text()).not.toContain("Check it against");
    await page.click("Back to the wiki");
    page.home.answers.wiki_page = new Error("no such page");
    await page.click(/API/);
    expect(page.toast()).toBe("Couldn't open it: no such page");
    expect(title()).toBe("Memory");
  });

  it("shows the repository you picked, and remembers it", async () => {
    await open();
    expect(repo().value).toBe("/r/api");
    await page.user.selectOptions(repo(), "/r/web");
    await page.pass();
    expect(page.home.got("wiki").at(-1)).toEqual({ t: "wiki", cwd: "/r/web" });
    expect(page.local.getItem("valk.wiki.repo")).toBe("/r/web");
    closePage();
    await open({ ready: (p) => p.local.setItem("valk.wiki.repo", "/r/web") });
    expect(repo().value).toBe("/r/web");
    closePage();
    // One that's gone isn't kept.
    await open({ ready: (p) => p.local.setItem("valk.wiki.repo", "/r/gone") });
    expect(repo().value).toBe("/r/api");
  });

  it("says what to do with no repository to show", async () => {
    await open({ list: repos() });
    expect(page.text()).toContain("No repository to show");
    await page.click("Start a session");
    expect(page.hash()).toBe("#/new");
  });

  it("says why it can't be read, and tries again", async () => {
    await open({ pages: new Error("no git") });
    expect(page.text()).toContain("Couldn't load the wikino git");
    page.home.answers.wiki = { t: "wiki", listing: { pages: [wikiPage("api")] } };
    await page.click("Retry");
    expect(screen.getByRole("button", { name: /API/ })).toBeTruthy();
  });
});

describe("the agent that writes it", () => {
  it("starts on a second tap, and opens", async () => {
    await open();
    expect(page.text()).toContain("No wiki yet");
    await page.click("Map this repo");
    expect(page.home.got("wiki_explore")).toEqual([]);
    page.home.answers.wiki_explore = { t: "session", info: { id: 9 } };
    page.home.holding = true;
    await page.click(/Start an agent to map this repo\? Tap again/);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Starting…" }).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.home.got("wiki_explore")).toMatchObject([{ cwd: "/r/api", stale: false }]);
    expect(page.hash()).toBe("#/s/9");
  });

  it("goes back to what it was when you don't tap again", async () => {
    await open();
    await page.click("Map this repo");
    await page.pass(5_000);
    expect(screen.getByRole("button", { name: "Map this repo" })).toBeTruthy();
  });

  it("rewrites only the stale pages, or says why it couldn't", async () => {
    await open({ pages: [wikiPage("api"), wikiPage("db", { stale: "x" })] });
    await page.click("Explore again");
    // Arming one disarms the other.
    await page.click("Refresh 1 stale");
    expect(screen.getByRole("button", { name: "Explore again" })).toBeTruthy();
    page.home.answers.wiki_explore = new Error("no claude");
    await page.click(/Tap again/);
    expect(page.home.got("wiki_explore")).toMatchObject([{ stale: true }]);
    expect(page.toast()).toBe("Couldn't start the wiki agent: no claude");
    expect(screen.getByRole("button", { name: "Refresh 1 stale" })).toBeTruthy();
  });

  it("starts on the machine whose wiki it is", async () => {
    await open({ box: true }, "box");
    page.box.answers.wiki_explore = { t: "session", info: { id: 9 } };
    await page.click("Map this repo");
    await page.click(/Tap again/);
    expect(page.home.got("wiki_explore")).toEqual([]);
    expect(page.hash()).toBe("#/s/9@box");
  });
});
