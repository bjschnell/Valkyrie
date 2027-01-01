// @vitest-environment happy-dom
// The repository picker, and adding one by its path in place.
import { useState } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { closePage, NOON, openPage, pickWord, screen, within, type Page } from "../screen.testkit";

const list = (...repos: { path: string; added?: boolean }[]) => ({ t: "repos", list: { repos: repos.map((r) => ({ label: r.path, last_ms: NOON, added: false, ...r })), folders: [], hidden: [] } });
let page: Page;
async function open(value = "/r/api") {
  page = await openPage();
  page.home.answers.repos = list({ path: "/r/api" }, { path: "/r/web" }, { path: "/x/web" });
  await page.pass(5_000);
  const { RepoSelect } = await import("./Repos");
  function Picker() {
    const [repo, setRepo] = useState(value);
    return <><RepoSelect value={repo} onChange={setRepo} none="No folder" /><p>picked {repo || "none"}</p></>;
  }
  await page.show(<Picker />);
}
const select = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Repository" });
const pick = async (name: string) => (await page.user.selectOptions(select(), within(select()).getByRole("option", { name })), await page.pass());
const path = () => screen.queryByRole<HTMLInputElement>("textbox");

afterEach(closePage);

describe("the picker", () => {
  it("names each repository, in full where two share a name", async () => {
    await open();
    expect(within(select()).getAllByRole("option").map((o) => o.textContent)).toEqual(["No folder", "/r/web", "/x/web", "api", "Add a repository…"]);
    await pick("/x/web");
    expect(page.text()).toContain("picked /x/web");
    await pick("No folder");
    expect(page.text()).toContain("picked none");
  });

  it("adds one by its path, and picks it", async () => {
    await open();
    await pick("Add a repository…");
    expect(document.activeElement).toBe(path());
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Add" }).disabled).toBe(true);
    await page.press(" {Enter}");
    expect(page.home.got("repo_edit")).toEqual([]);
    page.home.answers.repo_edit = new Error("not a git repository");
    await page.press("~/new{Enter}");
    expect(page.toast()).toBe("not a git repository");
    expect(path()!.value).toBe(" ~/new");
    page.home.answers.repo_edit = page.home.answers.repos = list({ path: "/r/api" }, { path: "/home/u/new", added: true });
    await page.click("Add");
    expect(page.home.got("repo_edit").at(-1)).toMatchObject({ edit: { do: "add", path: "~/new" } });
    expect(page.text()).toContain("picked /home/u/new");
    expect(path()).toBeNull();
    // Listed from now on, picked or not, and the field starts empty again.
    await pick("No folder");
    expect(within(select()).getByRole("option", { name: "new" })).toBeTruthy();
    await pick("Add a repository…");
    expect(path()!.value).toBe("");
  });

  it("stops adding with Escape, or by picking another", async () => {
    await open();
    await pick("Add a repository…");
    await page.press("{Escape}");
    expect(path()).toBeNull();
    await pick("Add a repository…");
    await pick("api");
    expect(path()).toBeNull();
  });

  it("leaves an input method's Enter and Escape to the keyboard (#793)", async () => {
    await open();
    await pick("Add a repository…");
    await page.fill(path()!, "~/日本");
    pickWord(path()!);
    await page.pass();
    expect(page.home.got("repo_edit")).toEqual([]);
    pickWord(path()!, "Escape");
    await page.pass();
    expect(path()?.value).toBe("~/日本");
  });
});
