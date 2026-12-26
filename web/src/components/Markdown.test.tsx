// @vitest-environment happy-dom
// Markdown as it's drawn: each block, what a link may open, and picking a block
// to comment on.
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Markdown, type BlockComments } from "./Markdown";

afterEach(cleanup);
const html = (text: string, more: object = {}) => render(<Markdown text={text} {...more} />).container.firstElementChild!;

describe("blocks", () => {
  it("draws headings, code, quotes, rules and lists", () => {
    const md = html("# One\n\n##### Deep\n\n```rs\nfn a() {}\n```\n\n> quoted\n\n---\n\n3. three\n4. four\n");
    expect([...md.querySelectorAll(".md-h")].map((h) => h.className)).toEqual(["md-h md-h1", "md-h md-h3"]);
    expect(md.querySelector("pre")!.textContent).toBe("fn a() {}");
    expect(md.querySelector("pre")!.dataset.lang).toBe("rs");
    expect(md.querySelector("blockquote")!.textContent).toBe("quoted");
    expect(md.querySelector("hr")).toBeTruthy();
    expect(md.querySelector("ol")!.start).toBe(3);
    expect(md.querySelectorAll("li")).toHaveLength(2);
  });

  it("draws a table with its columns aligned", () => {
    const md = html("| a | b |\n|:--|--:|\n| 1 | **2** |\n");
    expect([...md.querySelectorAll("th")].map((c) => c.style.textAlign)).toEqual(["left", "right"]);
    expect(md.querySelector("td strong")!.textContent).toBe("2");
  });

  it("draws a task list, done and not", () => {
    html("- [x] did\n- [ ] will\n");
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "done" }).checked).toBe(true);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "not done" }).disabled).toBe(true);
  });

  it("draws lists and quotes within others", () => {
    const md = html("- one\n  - inner\n- two\n\n> a\n>\n> - b\n");
    expect(md.querySelector("ul ul li")!.textContent).toBe("inner");
    expect(md.querySelector("blockquote li")!.textContent).toBe("b");
  });

  it("stops at a depth nobody writes, rather than going on for ever", () => {
    const md = html(`${"> ".repeat(40)}deep`);
    expect(md.querySelectorAll("blockquote").length).toBeLessThan(20);
    expect(md.textContent).toContain("deep");
  });
});

describe("words", () => {
  it("draws emphasis and code, and HTML as text", () => {
    const md = html("**b** *i* ~~s~~ `c` <img src=x onerror=alert(1)>");
    expect(["strong", "em", "del", "code"].map((t) => md.querySelector(t)?.textContent)).toEqual(["b", "i", "s", "c"]);
    expect(md.querySelector("img")).toBeNull();
    expect(md.textContent).toContain("<img");
  });

  it("opens links to the web only, away from here", () => {
    const md = html("[ok](https://a.b) [bad](javascript:alert(1)) [rel](b.md)");
    const links = [...md.querySelectorAll("a")];
    expect(links.map((a) => [a.getAttribute("href"), a.target, a.rel])).toEqual([["https://a.b", "_blank", "noreferrer noopener"]]);
    expect(md.textContent).toContain("rel");
  });

  it("links a relative path only where there's somewhere to go", () => {
    const md = html("[b](b.md) [out](../../x.md)", { rel: (h: string) => (h === "b.md" ? "docs/b.md" : null) });
    expect([...md.querySelectorAll<HTMLElement>("a")].map((a) => a.dataset.path)).toEqual(["docs/b.md"]);
  });

  it("links a doc's name to it, says when there's none, and leaves it be elsewhere", () => {
    const md = html("[[Plan]] [[Nope]]", { wiki: (t: string) => (t === "Plan" ? "7" : null), wikiHost: "box" });
    expect(md.querySelector("a")!.getAttribute("href")).toBe("#/memory/docs/7@box");
    expect(md.querySelector(".missing")!.textContent).toBe("Nope");
    cleanup();
    expect(html("[[Plan]]").textContent).toBe("[[Plan]]");
  });
});

describe("commenting on a block", () => {
  const picks: string[] = [];
  const comments = (more: Partial<BlockComments> = {}): BlockComments => ({ picked: null, counts: new Map(), pick: (q) => picks.push(q), ...more });
  const text = "# Goals\n\nShip it.\n\n- one\n- two\n\n  more\n";

  it("picks the one tapped, by its words, or with Enter", () => {
    picks.length = 0;
    html(text, { comments: comments() });
    fireEvent.click(screen.getByText("Goals"));
    fireEvent.keyDown(screen.getByText("one"), { key: "Enter" });
    fireEvent.keyDown(screen.getByText("one"), { key: "a" });
    // A block within an item is picked alone.
    fireEvent.click(screen.getByText("more"));
    expect(picks).toEqual(["Goals", "one", "more"]);
  });

  it("leaves a link's tap to the link, and a selection's to the selection", () => {
    picks.length = 0;
    // One to a file here: a click on one to the web would really go there.
    html("# Goals\n\nSee [it](b.md).", { comments: comments(), rel: () => "b.md" });
    fireEvent.click(screen.getByRole("link"));
    getSelection()!.selectAllChildren(screen.getByText("Goals"));
    fireEvent.click(screen.getByText("Goals"));
    getSelection()!.removeAllRanges();
    expect(picks).toEqual([]);
  });

  it("marks the one picked, and how many comments each has", () => {
    html(text, { comments: comments({ picked: "Goals", counts: new Map([["one", 2]]) }) });
    expect(screen.getByText("Goals").className).toContain("md-picked");
    expect(screen.getByText("one").getAttribute("data-comments")).toBe("2");
    expect(screen.getByText("one").className).toContain("md-commented");
  });
});
