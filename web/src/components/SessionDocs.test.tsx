// @vitest-environment happy-dom
// The docs pane beside a session: its list, one doc or file read in it, its
// links and its keys.
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { closePage, NOON, openPage, screen, type Page } from "../screen.testkit";
import type { Doc, SessionFile } from "../proto";
import type { Reading } from "./SessionDocs";

const doc = (key: string, title: string, more: object = {}) =>
  ({ id: Number(key) || 0, key, title, kind: "plan", path: `${title}.md`, by: "claude", created: new Date(NOON).toISOString(), ...more }) as Doc;
const file = (path: string, modified: number | null = NOON / 1000) => ({ path, modified }) as SessionFile;

let page: Page;
let said: string[] = [];
interface Setup {
  docs?: Doc[] | null;
  files?: SessionFile[] | null;
  failed?: string | null;
  reading?: Reading | null;
  host?: string;
}
async function open({ docs = [], files = [], failed = null, reading: at = null, host = "" }: Setup = {}, text: Record<string, string> = {}) {
  said = [];
  page = await openPage({ box: host !== "" });
  await page.pass(5_000);
  const d = host ? page.box : page.home;
  d.answers.docs = { t: "docs", docs: docs ?? [] };
  d.answers.open_doc = (m) => ({ t: "doc", doc: { ...doc(m.key as string, `Doc ${m.key as string}`), text: text[m.key as string] ?? "" } });
  d.answers.read_session_file = (m) => ({ t: "session_file_text", file: { path: m.path }, text: text[m.path as string] ?? "" });
  const { SessionDocs } = await import("./SessionDocs");
  function Pane() {
    const [reading, setReading] = useState<Reading | null>(at);
    return (
      <SessionDocs session={4} host={host} docs={docs} files={files} failed={failed} reading={reading} onRead={setReading}
        onClose={() => said.push("close")} onChanges={() => said.push("changes")} />
    );
  }
  await page.show(<Pane />);
}
const title = () => document.querySelector(".session-docs-title")!.textContent;
const picked = () => document.querySelector(".doc-row.current .row-name")?.textContent;

afterEach(closePage);

describe("the list", () => {
  it("has its docs, then the files on its branch, and opens one", async () => {
    await open({ docs: [doc("1", "Plan"), doc("", "", { path: "yours.md" })], files: [file("a/notes.md"), file("log.txt", null)] }, { "1": "---\nid: 1\n---\nThe plan" });
    expect([...document.querySelectorAll(".row-name")].map((e) => e.textContent)).toEqual(["Plan", "yours.md", "a/notes.md", "log.txt"]);
    expect(page.text()).toContain("Files on its branch");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /yours/ }).disabled).toBe(true);
    await page.click(/Plan/);
    expect(title()).toBe("Doc 1");
    expect(page.text()).toContain("The plan");
    expect(screen.getByRole("link", { name: "Open in Docs" }).getAttribute("href")).toBe("#/memory/docs/1");
    await page.click("Back to this session's docs");
    expect(title()).toBe("From this session");
    await page.click("Close");
    expect(said).toEqual(["close"]);
  });

  it("says when there's nothing, why it can't be listed, or that it's coming", async () => {
    await open();
    expect(page.text()).toContain("hasn't written a doc");
    closePage();
    await open({ docs: null, failed: "no session" });
    expect(page.text()).toContain("Couldn't list them: no session");
    closePage();
    await open({ docs: null, files: null });
    expect(page.text()).not.toContain("hasn't written");
  });
});

describe("a file", () => {
  it("is read there, and its links to others open there too", async () => {
    await open({ files: [file("docs/a.md"), file("log.txt")], host: "box" }, { "docs/a.md": "See [b](b.md) and [web](https://x.y).", "docs/b.md": "# B" });
    await page.click(/a\.md/);
    expect(title()).toBe("a.md");
    expect(screen.getByRole("link", { name: "web" }).getAttribute("href")).toBe("https://x.y");
    await page.click("b", "link");
    expect(title()).toBe("b.md");
    expect(page.box.got("read_session_file").map((m) => [m.session, m.path])).toEqual([[4, "docs/a.md"], [4, "docs/b.md"]]);
    expect(page.home.got("read_session_file")).toEqual([]);
  });

  it("of text shows as it is", async () => {
    await open({ files: [file("log.txt")], reading: { file: "log.txt" } }, { "log.txt": "# not a heading" });
    expect(document.querySelector("pre")!.textContent).toBe("# not a heading");
    // The only one: back closes the pane.
    await page.click("Close");
    expect(said).toEqual(["close"]);
  });

  it("that can't be read says why", async () => {
    await open({ files: [file("a.md"), file("b.md")] });
    page.home.answers.read_session_file = new Error("outside the repository");
    await page.click(/a\.md/);
    expect(page.text()).toContain("Couldn't open it: outside the repository");
  });
});

describe("a doc", () => {
  it("opens the docs it links to in the pane", async () => {
    await open({ docs: [doc("1", "Plan"), doc("2", "Notes")] }, { "1": "See [[Notes]].", "2": "Noted" });
    await page.click(/Plan/);
    await page.click("Notes", "link");
    expect(page.text()).toContain("Noted");
    expect(page.hash()).toBe("");
  });

  it("that can't be opened says why, and one that isn't one is never asked for", async () => {
    await open({ docs: [doc("1", "Plan"), doc("2", "Notes")] });
    page.home.answers.open_doc = new Error("gone");
    await page.click(/Plan/);
    expect(page.text()).toContain("Couldn't open it: gone");
    closePage();
    await open({ reading: { doc: "../x" } });
    expect(page.text()).toContain("That isn't a doc.");
    expect(page.home.got("open_doc")).toEqual([]);
  });
});

describe("one that's open (#775)", () => {
  it("shows what its agent edits in it, where you'd scrolled to", async () => {
    const text = { "1": "First plan", "a.md": "First notes" };
    await open({ docs: [doc("1", "Plan")], files: [file("a.md")] }, text);
    for (const [row, key] of [[/Plan/, "1"], [/a\.md/, "a.md"]] as const) {
      await page.click(row);
      expect(page.text()).toContain("First");
      const scrolled: unknown[] = [];
      document.querySelector(".session-docs-body")!.scrollTo = ((o: unknown) => void scrolled.push(o)) as never;
      text[key] = "Second thoughts";
      await page.pass(6_000);
      expect(page.text()).toContain("Second thoughts");
      expect(page.text()).not.toContain("First");
      expect(scrolled).toEqual([]);
      await page.click("Back to this session's docs");
    }
  });

  it("is read again as you come back to the page, not while you're away", async () => {
    const text = { "1": "First plan" };
    await open({ reading: { doc: "1" } }, text);
    const seen = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    text["1"] = "Second thoughts";
    await page.pass(20_000);
    expect(page.home.got("open_doc")).toHaveLength(1);
    seen.mockRestore();
    document.dispatchEvent(new Event("visibilitychange"));
    await page.pass();
    expect(page.text()).toContain("Second thoughts");
  });

  it("stays when it can't be read again", async () => {
    await open({ reading: { doc: "1" } }, { "1": "The plan" });
    page.home.answers.open_doc = new Error("gone");
    await page.pass(6_000);
    expect(page.text()).toContain("The plan");
    expect(page.text()).not.toContain("Couldn't open it");
  });
});

describe("its keys", () => {
  it("pick, read, go back and close", async () => {
    await open({ docs: [doc("1", "Plan")], files: [file("a.md")] });
    expect(picked()).toBe("Plan");
    await page.press("jj");
    expect(picked()).toBe("a.md");
    await page.press("{Enter}");
    expect(title()).toBe("a.md");
    const scrolled: number[] = [];
    document.querySelector(".session-docs-body")!.scrollBy = ((o: ScrollToOptions) => void scrolled.push(o.top!)) as never;
    await page.press("jk");
    expect(scrolled).toEqual([80, -80]);
    await page.press("{Escape}");
    expect(title()).toBe("From this session");
    expect(picked()).toBe("a.md");
    await page.press("k");
    expect(picked()).toBe("Plan");
    await page.press("CD{Escape}");
    expect(said).toEqual(["changes", "close", "close"]);
  });

  it("leave the page's others, a field's, a sheet's and a button's alone", async () => {
    await open({ docs: [doc("1", "Plan"), doc("2", "Notes")] });
    const heard: string[] = [];
    window.addEventListener("keydown", (e) => heard.push(e.key));
    await page.press("jx{Control>}j{/Control}");
    expect(heard).toEqual(["x", "Control", "j"]);
    expect(picked()).toBe("Notes");
    document.body.insertAdjacentHTML("beforeend", "<textarea></textarea>");
    await page.user.click(document.querySelector("textarea")!);
    await page.press("k");
    expect(picked()).toBe("Notes");
    document.querySelector("textarea")!.remove();
    document.body.insertAdjacentHTML("beforeend", "<dialog open></dialog>");
    await page.press("{Escape}");
    expect(said).toEqual([]);
    document.querySelector("dialog")!.remove();
    screen.getByRole("button", { name: "Close" }).focus();
    await page.press("{Enter}");
    expect(said).toEqual(["close"]);
  });

  it("don't open yours, which has no page", async () => {
    await open({ docs: [doc("", "Yours", { path: "y.md" }), doc("2", "Notes")] });
    await page.press("{Enter}");
    expect(title()).toBe("From this session");
  });
});
