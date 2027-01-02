// @vitest-environment happy-dom
// The Docs page: the list, a doc with its comments, light editing, its history,
// and deleting it and getting it back.
import { afterEach, describe, expect, it } from "vitest";
import { closePage, fireEvent, NOON, openPage, pickWord, screen, within, type Page, type Size } from "../screen.testkit";
import { item } from "../store.testkit";

const SECS = NOON / 1000;
const doc = (id: number, title: string, more: object = {}) => ({
  id, key: id ? String(id) : "p0123456789abcdef", title, kind: "plan", path: `${title}.md`, by: "claude", session: "s1",
  created: new Date(NOON - 3_600_000).toISOString(), hash: `h${id}`, ...more,
});
const comment = (id: number, more: object = {}) => ({ id, quote: null, text: `c${id}`, state: "open", at: SECS - 60 * id, ...more });

let page: Page;
interface Setup {
  size?: Size;
  box?: boolean;
  docs?: object[] | Error;
  gone?: object[] | Error;
  /** The doc `open_doc` gives. */
  doc?: object | Error;
  comments?: object[] | Error;
}
async function load({ size, box = false, docs = [], gone = [], doc: one, comments = [] }: Setup) {
  page = await openPage({ size, box });
  for (const d of [page.home, page.box]) {
    d.answers.docs = docs instanceof Error ? docs : { t: "docs", docs, unread: 1, at: 55 };
    d.answers.deleted_docs = gone instanceof Error ? gone : { t: "deleted_docs", docs: gone };
    if (one) d.answers.open_doc = one instanceof Error ? one : { t: "doc", doc: one };
    d.answers.doc_comments = comments instanceof Error ? comments : { t: "doc_comments", comments };
  }
  await page.pass(5_000);
}
async function list(setup: Setup = {}, host = "") {
  await load(setup);
  if (host) page.store.pickHost(host);
  const { DocsList } = await import("./Docs");
  await page.show(<DocsList />);
}
async function view(setup: Setup = {}, { key = "7", host = "" } = {}) {
  await load({ doc: doc(7, "Plan", { text: "---\nid: 7\n---\n# Goals\n\nShip [[Notes]] soon.\n\n- one\n" }), ...setup });
  const { DocView } = await import("./Docs");
  await page.show(<DocView docKey={key} host={host} />);
}
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const field = () => screen.getByRole<HTMLTextAreaElement>("textbox");

afterEach(closePage);

describe("the list", () => {
  it("groups them, says who wrote each and which are new, and marks them read", async () => {
    await list({ docs: [doc(1, "Plan", { path: "api/Plan.md", unread: true }), doc(0, "Mine", { path: "api/Mine.md" }), doc(2, "", { path: "x.md", by: "human", session: null })] });
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["Agent-level 1", "api 2"]);
    expect(screen.getByRole("button", { name: /Plan/ }).textContent).toContain("claude · s1");
    expect(screen.getAllByLabelText("unread")).toHaveLength(1);
    expect(screen.getByRole("button", { name: /Mine/ }).textContent).toContain("yours");
    expect(screen.getByRole("button", { name: /x\.md/ }).textContent).toContain("you");
    expect(page.home.got("docs_seen")).toEqual([{ t: "docs_seen", at: 55 }]);
    await page.click(/Plan/);
    expect(page.hash()).toBe("#/memory/docs/1");
  });

  it("says what goes here when there's none, and leaves with q", async () => {
    await list();
    expect(page.text()).toContain("No docs yet");
    await page.click("Open Home");
    expect(page.hash()).toBe("#/");
    location.hash = "#/docs";
    await page.press("q");
    expect(page.hash()).toBe("#/");
    location.hash = "#/docs";
    await page.click("Back");
    expect(page.hash()).toBe("#/");
  });

  it("says when they can't be read, and tries again", async () => {
    await list({ docs: new Error("disk") });
    expect(page.text()).toContain("couldn't ask the daemon");
    page.home.answers.docs = { t: "docs", docs: [doc(1, "Plan")], unread: 0, at: 1 };
    await page.click("Retry");
    expect(button(/Plan/)).toBeTruthy();
  });

  it("shows another machine's, and opens them there", async () => {
    await list({ box: true, docs: [doc(1, "Plan")] }, "box");
    expect(page.box.got("docs_seen")).toEqual([{ t: "docs_seen", at: 55 }]);
    expect(page.home.got("docs_seen")).toEqual([]);
    await page.click(/Plan/);
    expect(page.hash()).toBe("#/memory/docs/1@box");
    await page.drop(page.box);
    expect(page.text()).toMatch(/box isn't connected|Connecting to box/);
    expect(button(/Plan/)).toBeNull();
  });

  it("puts a deleted one back, and says when another took its name", async () => {
    const gone = { token: "t1", title: "Old", path: "Old.md", at: SECS - 60 };
    await list({ docs: [doc(1, "Plan")], gone: [gone] });
    expect(page.text()).toContain("Recently deleted 1");
    page.home.answers.undelete_doc = new Error("too late");
    await page.click("Put back");
    expect(page.toast()).toBe("Couldn't put it back: too late");
    page.home.answers.undelete_doc = { t: "doc", doc: doc(9, "Old") };
    await page.click("Put back");
    expect(page.toast()).toBe("Put back “Old”.");
    expect(page.hash()).toBe("#/memory/docs/9");
    closePage();
    await list({ docs: [doc(1, "Plan")], gone: [gone] });
    page.home.answers.undelete_doc = { t: "doc", doc: doc(9, "Old", { path: "Old 2.md" }) };
    await page.click("Put back");
    expect(page.toast()).toBe("Put back as Old 2.md: a file took its name.");
  });
});

describe("a doc", () => {
  it("is read with its links to others, and what it's from", async () => {
    await view({ docs: [doc(8, "Notes")], doc: doc(7, "Plan", { text: "Ship [[Notes]] and [[Nope]].", item: 3, commit: "abcdef0123", edited: ["codex, yesterday", "human, today"] }) });
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Plan");
    expect(screen.getByRole("link", { name: "Notes" }).getAttribute("href")).toBe("#/memory/docs/8");
    expect(screen.queryByRole("link", { name: "Nope" })).toBeNull();
    expect(page.text()).toContain("backlog #3");
    // Tucked away, its times said for people (#724).
    const from = document.querySelector<HTMLDetailsElement>(".doc-meta details")!;
    expect(from.open).toBe(false);
    expect(from.textContent).toContain("Plan.mdWritten at commit abcdef01");
    expect(from.textContent).toContain("Edited by codex, yesterdayEdited by human, today");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/memory/docs");
  });

  it("numbers its backlog item as you know it", async () => {
    await load({ doc: doc(7, "Plan", { text: "x", item: 3 }) });
    page.store.useApp.setState({ items: [item(3, { number: 41 })] as never });
    const { DocView } = await import("./Docs");
    await page.show(<DocView docKey="7" host="" />);
    expect(page.text()).toContain("backlog #41");
  });

  it("on another machine says so, and its links stay there", async () => {
    await view({ box: true, docs: [doc(8, "Notes")] }, { host: "box" });
    expect(page.text()).toContain("on box");
    expect(page.box.got("open_doc")).toEqual([{ t: "open_doc", key: "7" }]);
    expect(page.home.got("open_doc")).toEqual([]);
    expect(screen.getByRole("link", { name: "Notes" }).getAttribute("href")).toBe("#/memory/docs/8@box");
  });

  it("that can't be opened says why, and tries again", async () => {
    await view({ doc: new Error("no such doc") });
    expect(page.text()).toContain("no such doc");
    page.home.answers.open_doc = { t: "doc", doc: doc(7, "Plan", { text: "Here" }) };
    await page.click("Retry");
    expect(page.text()).toContain("Here");
  });

  it("that isn't one is never asked for", async () => {
    await view({}, { key: "../etc" });
    expect(page.text()).toContain("That isn't a doc.");
    expect(page.home.got("open_doc")).toEqual([]);
    await page.press("q");
    expect(page.hash()).toBe("#/memory/docs");
  });

  it("of yours, with no id, takes no comments and has no history", async () => {
    await view({ doc: doc(0, "Mine", { text: "Hello" }) }, { key: "p0123456789abcdef" });
    expect(button("Comment")).toBeNull();
    expect(button("History")).toBeNull();
    expect(button("Edit")).toBeTruthy();
    expect(page.home.got("doc_comments")).toEqual([]);
  });
});

describe("a doc that's open (#775)", () => {
  const edited = () => (page.home.answers.open_doc = { t: "doc", doc: doc(7, "Plan", { text: "Second thoughts", hash: "h8" }) });

  it("shows what its agent edits in it, and keeps the comment you're writing", async () => {
    await view({ comments: [comment(1)] });
    await page.click("Comment");
    await page.fill(field(), "Half a thou");
    edited();
    await page.pass(6_000);
    expect(page.text()).toContain("Second thoughts");
    expect(page.text()).not.toContain("Goals");
    expect(page.text()).toContain("c1");
    expect(field().value).toBe("Half a thou");
  });

  it("is left alone while you edit it, and is the new one after", async () => {
    await view();
    await page.click("Edit");
    await page.fill(field(), "Mine");
    edited();
    await page.pass(6_000);
    expect(field().value).toBe("Mine");
    await page.click("Discard");
    await page.pass(6_000);
    expect(page.text()).toContain("Second thoughts");
  });
});

describe("its comments", () => {
  it("go on a block you tap, and its session hears them", async () => {
    await view();
    expect(page.text()).toContain("Tap a heading, paragraph");
    fireEvent.click(screen.getByText("Goals"));
    await page.pass();
    const dialog = screen.getByRole("dialog", { name: "Comment" });
    expect(dialog.textContent).toContain("Goals");
    expect(document.activeElement).toBe(field());
    expect(within(dialog).getByRole<HTMLButtonElement>("button", { name: "Comment" }).disabled).toBe(true);
    // Nothing but spaces isn't a comment.
    await page.press(" {Control>}{Enter}{/Control}");
    expect(page.home.got("comment_doc")).toEqual([]);
    page.home.answers.comment_doc = { t: "doc_comments", comments: [comment(1, { quote: "Goals", text: "Which?", state: "sent", sent_to: "s1" })], to: "s1" };
    await page.press("Which?{Control>}{Enter}{/Control}");
    expect(page.home.got("comment_doc")).toEqual([{ t: "comment_doc", key: "7", text: "Which?", quote: "Goals" }]);
    expect(page.toast()).toBe("s1 hears it at its next prompt.");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(page.text()).toContain("to s1");
    expect(screen.getAllByText("Goals")[0].getAttribute("data-comments")).toBe("1");
  });

  it("aren't started by a second tap on the block, which lets go of it", async () => {
    await view();
    for (const open of [1, 0]) {
      fireEvent.click(screen.getByText("Goals", { selector: ".md-h" }));
      await page.pass();
      expect(screen.queryAllByRole("dialog")).toHaveLength(open);
    }
  });

  it("go on the whole doc, and say when no session is there to hear", async () => {
    await view();
    await page.click("Comment");
    expect(screen.getByRole("dialog").textContent).toContain("On the whole doc");
    await page.press("Shorter{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    await page.click("Comment");
    await page.press("Shorter");
    page.home.answers.comment_doc = { t: "doc_comments", comments: [comment(1, { text: "Shorter" })] };
    await page.user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Comment" }));
    await page.pass();
    expect(page.home.got("comment_doc")).toEqual([{ t: "comment_doc", key: "7", text: "Shorter" }]);
    expect(page.toast()).toContain("isn't running");
  });

  it("aren't dropped by an input method's Escape", async () => {
    await view();
    await page.click("Comment");
    await page.fill(field(), "日本");
    pickWord(field(), "Escape");
    await page.pass();
    expect(screen.getByRole("dialog")).toBeTruthy();
    expect(field().value).toBe("日本");
  });

  it("keep what you wrote when it didn't go", async () => {
    await view();
    await page.click("Comment");
    page.home.answers.comment_doc = new Error("gone");
    await page.press("Shorter{Control>}{Enter}{/Control}");
    expect(page.toast()).toBe("Couldn't comment: gone");
    expect(field().value).toBe("Shorter");
    // And it can be sent again.
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("comment_doc")).toHaveLength(2);
    await page.click("Cancel");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("list the open ones first, and close", async () => {
    await view({ comments: [comment(1, { state: "resolved" }), comment(3), comment(2, { quote: "Goals" })] });
    const shown = () => [...document.querySelectorAll(".doc-comment-text")].map((e) => e.textContent);
    expect(shown()).toEqual(["c2", "c3", "c1"]);
    expect(page.text()).toContain("Comments 2");
    expect(screen.getAllByRole("button", { name: "Resolve" })).toHaveLength(2);
    page.home.answers.resolve_comment = new Error("busy");
    await page.user.click(screen.getAllByRole("button", { name: "Resolve" })[0]);
    await page.pass();
    expect(page.toast()).toBe("Couldn't close it: busy");
    page.home.answers.resolve_comment = { t: "doc_comments", comments: [comment(3)] };
    await page.user.click(screen.getAllByRole("button", { name: "Resolve" })[0]);
    await page.pass();
    expect(page.home.got("resolve_comment")[1]).toEqual({ t: "resolve_comment", key: "7", comment: 2 });
    expect(shown()).toEqual(["c3"]);
  });

  it("don't keep the doc from being read when they can't be", async () => {
    await view({ comments: new Error("x") });
    expect(page.text()).toContain("Ship");
  });
});

describe("editing it", () => {
  const edit = async () => {
    await page.click("Edit");
    return field();
  };

  it("saves what changed over the version it read", async () => {
    await view();
    const box = await edit();
    expect(box.value).toContain("# Goals");
    expect(box.value).not.toContain("id: 7");
    expect(button("Save")!.disabled).toBe(true);
    // With nothing changed, the key saves nothing.
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("save_doc")).toEqual([]);
    await page.fill(box, "# New");
    await page.click("Preview", "tab");
    expect(document.querySelector(".doc-preview")!.textContent).toBe("New");
    await page.click("Write", "tab");
    page.home.answers.save_doc = { t: "doc_saved", doc: doc(7, "Plan", { text: "# New", hash: "h2" }) };
    await page.user.click(field());
    await page.press("{Control>}{Enter}{/Control}");
    expect(page.home.got("save_doc")).toEqual([{ t: "save_doc", key: "7", base: "h7", body: "# New" }]);
    expect(page.toast()).toBe("Saved.");
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(page.text()).toContain("New");
  });

  it("is left with back or Escape, or discarded", async () => {
    await view();
    await edit();
    await page.click("Back to the doc");
    expect(button("Edit")).toBeTruthy();
    await page.fill(await edit(), "x");
    await page.click("Discard");
    expect(page.text()).toContain("Goals");
    await edit();
    await page.click("Cancel");
    expect(page.home.got("save_doc")).toEqual([]);
  });

  it("keeps your text when it couldn't be saved", async () => {
    await view();
    await page.fill(await edit(), "mine");
    page.home.answers.save_doc = new Error("disk full");
    await page.click("Save");
    expect(page.toast()).toBe("Couldn't save: disk full");
    expect(field().value).toBe("mine");
  });

  it("goes to the doc's new address when saving gave it an id", async () => {
    await view({ doc: doc(0, "Mine", { text: "a" }) }, { key: "p0123456789abcdef" });
    await page.fill(await edit(), "b");
    page.home.answers.save_doc = { t: "doc_saved", doc: doc(12, "Mine", { text: "b" }) };
    await page.click("Save");
    expect(page.hash()).toBe("#/memory/docs/12");
  });

  describe("while someone else did", () => {
    const clash = async (edited?: string[], by = "claude") => {
      await view({ doc: doc(7, "Plan", { text: "same\nold" }) });
      await page.fill(await edit(), "same\nmine");
      page.home.answers.save_doc = { t: "doc_saved", conflict: true, doc: doc(7, "Plan", { text: "same\ntheirs", hash: "h9", edited, by }) };
      await page.click("Save");
    };

    it("shows both, the lines that differ marked, and saves nothing", async () => {
      await clash(["codex, today"]);
      expect(page.text()).toContain("since you opened it (codex)");
      expect([...document.querySelectorAll(".doc-line-new")].map((e) => e.textContent)).toEqual(["mine", "theirs"]);
      closePage();
      await clash(undefined, "human");
      expect(page.text()).toContain("(you, maybe in Obsidian)");
    });

    it("takes theirs", async () => {
      await clash();
      await page.click("Use theirs");
      expect(page.text()).toContain("theirs");
      expect(screen.queryByRole("textbox")).toBeNull();
      expect(page.home.got("save_doc")).toHaveLength(1);
    });

    it("puts yours over it, or keeps editing, on top of theirs", async () => {
      await clash();
      page.home.answers.save_doc = { t: "doc_saved", doc: doc(7, "Plan", { text: "same\nmine" }) };
      await page.click("Save mine over it");
      expect(page.home.got("save_doc")[1]).toMatchObject({ base: "h9", body: "same\nmine" });
      closePage();
      await clash();
      await page.click("Keep editing");
      expect(field().value).toBe("same\nmine");
      await page.click("Save");
      expect(page.home.got("save_doc")[1]).toMatchObject({ base: "h9" });
    });
  });
});

describe("its history", () => {
  const versions = [{ version: "v2", at: SECS - 60, by: "codex", size: 2048 }, { version: "v1", at: SECS - 120, by: "human", size: 10 }];
  const open = async (more: Setup = {}) => {
    await view(more);
    page.home.answers.doc_history = (m) => ({ t: "doc_history", versions, text: m.version ? `---\na: 1\n---\nwas ${m.version as string}` : null });
    await page.click("History");
  };
  const rows = () => [...document.querySelectorAll(".doc-version-row")] as HTMLElement[];

  it("lists each version, and shows one when tapped", async () => {
    await open();
    expect(rows().map((r) => r.querySelector(".row-sub")!.textContent)).toEqual(["codex · 2.0 KB", "you · 10 B"]);
    await page.user.click(rows()[0]);
    await page.pass();
    expect(document.querySelector(".doc-version-text")!.textContent).toBe("was v2");
    await page.user.click(rows()[0]);
    await page.pass();
    expect(document.querySelector(".doc-version-text")).toBeNull();
    page.home.answers.doc_history = new Error("gone");
    await page.user.click(rows()[1]);
    await page.pass();
    expect(page.toast()).toBe("Couldn't open it: gone");
  });

  it("puts one back, unless the doc changed or it can't", async () => {
    await open();
    const restore = async () => (await page.user.click(screen.getAllByRole("button", { name: "Restore" })[1]), await page.pass());
    page.home.answers.restore_doc = new Error("disk");
    await restore();
    expect(page.toast()).toBe("Couldn't restore it: disk");
    page.home.answers.restore_doc = { t: "doc_saved", conflict: true, doc: doc(7, "Plan", { text: "newer", hash: "h8" }) };
    await restore();
    expect(page.toast()).toContain("It changed since you opened it");
    page.home.answers.restore_doc = { t: "doc_saved", doc: doc(7, "Plan", { text: "was v1", hash: "h10" }) };
    await restore();
    expect(page.home.got("restore_doc").map((m) => [m.version, m.base])).toEqual([["v1", "h7"], ["v1", "h7"], ["v1", "h8"]]);
    expect(page.toast()).toContain("Restored.");
    expect(page.text()).toContain("was v1");
    expect(button("History")).toBeTruthy();
  });

  it("says when there's none, or why it can't be read", async () => {
    await view();
    page.home.answers.doc_history = { t: "doc_history", versions: [] };
    await page.click("History");
    expect(page.text()).toContain("No past versions yet");
    await page.press("q");
    page.home.answers.doc_history = new Error("disk");
    await page.click("History");
    expect(page.text()).toContain("disk");
    page.home.answers.doc_history = { t: "doc_history", versions };
    await page.click("Retry");
    expect(rows()).toHaveLength(2);
  });
});

describe("deleting it", () => {
  it("goes back to the list, with an Undo that brings it back", async () => {
    await view();
    page.home.answers.delete_doc = { t: "doc_deleted", token: "t9" };
    await page.click("Delete");
    expect(page.home.got("delete_doc")).toEqual([{ t: "delete_doc", key: "7", base: "h7" }]);
    expect(page.hash()).toBe("#/memory/docs");
    const toast = page.state().toast!;
    expect(toast.text).toBe("Deleted “Plan”.");
    page.home.answers.undelete_doc = new Error("too late");
    toast.action!.run();
    await page.pass();
    expect(page.toast()).toBe("Couldn't put it back: too late");
    page.home.answers.undelete_doc = { t: "doc", doc: doc(7, "Plan") };
    toast.action!.run();
    await page.pass();
    expect(page.home.got("undelete_doc")[0]).toEqual({ t: "undelete_doc", token: "t9" });
    expect(page.hash()).toBe("#/memory/docs/7");
  });

  it("doesn't when it changed since you opened it, or can't", async () => {
    await view();
    page.home.answers.delete_doc = { t: "doc_saved", conflict: true, doc: doc(7, "Plan", { text: "newer", hash: "h8" }) };
    await page.click("Delete");
    expect(page.toast()).toContain("delete again to delete it");
    expect(page.text()).toContain("newer");
    page.home.answers.delete_doc = new Error("disk");
    await page.click("Delete");
    expect(page.home.got("delete_doc")[1]).toMatchObject({ base: "h8" });
    expect(page.toast()).toBe("Couldn't delete it: disk");
  });
});
