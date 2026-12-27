// @vitest-environment happy-dom
// Memory: its shelves of decisions, skills, policies, habits and lessons, one
// read in full and what you do to it, the proposals on top, and the Review tab.
import { afterEach, describe, expect, it } from "vitest";
import { closePage, NOON, openPage, screen, within, type Page, type Size } from "../screen.testkit";
import type { MemoryShelf } from "../lib/routes";

const SECS = NOON / 1000;
const HOUR = 3600;
const decision = (id: number, title: string, more: object = {}) => ({
  id, project: "/r/api", title, body: "", kind: "decision", status: "active", created: SECS - HOUR, updated: SECS - HOUR,
  provenance: { by: "claude", session: null, commit: null }, ...more,
});
const lesson = (call: string, text: string, more: object = {}, label: object = {}) => ({
  project: "/r/api", stale: null, ...more,
  label: { conversation: "3a345b16-aaaa", call, text, session: "s4", created: SECS - HOUR, commit: null, ...label },
});
const card = (id: number, group: string, more: object = {}, of: object = {}) => ({
  decision: decision(id, `rule ${id}`, of), group, accepted: SECS - 10 * 24 * HOUR, sessions: 12, reads: 3, ...more,
});

let page: Page;
interface Setup {
  size?: Size;
  box?: boolean;
  decisions?: object[] | Error;
  lessons?: object[] | Error;
  proposals?: object[];
  cards?: object[] | Error;
  reached?: object[] | Error;
}
async function open(shelf: MemoryShelf | null, { size = "wide", box = false, decisions = [], lessons = [], proposals = [], cards = [], reached = [] }: Setup = {}, host = "") {
  page = await openPage({ size, box });
  for (const d of [page.home, page.box]) {
    d.answers.decisions = decisions instanceof Error ? decisions : { t: "decisions", decisions };
    d.answers.lessons = lessons instanceof Error ? lessons : { t: "lessons", lessons };
    d.answers.decision_cards = cards instanceof Error ? cards : { t: "decision_cards", cards };
    d.answers.served_to = reached instanceof Error ? reached : { t: "served_to", sessions: reached };
  }
  await page.pass(5_000);
  if (host) page.store.pickHost(host);
  await page.push(host ? page.box : page.home, { t: "proposals", items: proposals });
  location.hash = "#/memory";
  const { DecisionList } = await import("./DecisionList");
  await page.show(<DecisionList shelf={shelf} />);
}
const rows = () => [...document.querySelectorAll(".mem-row .row-name")].map((e) => e.textContent);
const row = (name: string | RegExp) => screen.getByRole("button", { name });
const button = (name: string | RegExp) => screen.queryByRole<HTMLButtonElement>("button", { name });
const field = (name: string | RegExp) => screen.getByLabelText<HTMLInputElement>(name);
const detail = () => document.querySelector<HTMLElement>(".mem-detail");
/** What was asked of a decision, as `id action`. */
const reviewed = (d = page.home) => d.got("review").map((m) => [m.id, m.action]);

afterEach(closePage);

describe("a shelf", () => {
  const all = [
    decision(1, "Use tokio", { body: "It fits.", scope: ["crates/**"], pinned: true }),
    decision(2, "No panics", { kind: "constraint", project: "/r/web" }),
    decision(3, "How to release", { kind: "skill" }),
    decision(4, "Ship to a PR", { kind: "policy" }),
    decision(5, "Say it plainly", { project: "~user" }),
    decision(6, "Old way", { status: "retired" }),
    decision(7, "Asked", { status: "proposed" }),
  ];

  it.each<[MemoryShelf, string[]]>([
    ["decisions", ["Use tokio", "No panics"]],
    ["skills", ["How to release"]],
    ["policies", ["Ship to a PR"]],
    ["habits", ["Say it plainly"]],
  ])("%s holds its own, in use", async (shelf, want) => {
    await open(shelf, { decisions: all });
    expect(rows()).toEqual(want);
  });

  it("filters by words, by project, and to those that ended", async () => {
    await open("decisions", { decisions: all });
    await page.press("/");
    expect(document.activeElement).toBe(field("Filter by words"));
    await page.press("CRATES tokio");
    expect(rows()).toEqual(["Use tokio"]);
    await page.press("zzz");
    expect(page.text()).toContain("Nothing matches those words");
    await page.click("Clear the filter");
    await page.click("web", "radio");
    expect(rows()).toEqual(["No panics"]);
    await page.click("ended", "radio");
    expect(page.text()).toContain("No ended decisions yet");
    await page.click("Show what's in use");
    expect(rows()).toEqual(["No panics"]);
    await page.click("all", "radio");
    await page.click("ended", "radio");
    expect(rows()).toEqual(["Old way"]);
  });

  it("offers every project again when the one picked has none left", async () => {
    await open("decisions", { decisions: [decision(1, "A"), decision(2, "B", { project: "/r/web" }), decision(3, "C", { project: "/r/cli" })] });
    await page.click("web", "radio");
    page.home.answers.decisions = { t: "decisions", decisions: [decision(1, "A"), decision(3, "C", { project: "/r/cli" })] };
    await page.push(page.home, { t: "proposals", items: [] });
    await page.click("Show every project");
    expect(rows()).toEqual(["A", "C"]);
  });

  it.each<[MemoryShelf, string]>([
    ["decisions", "No decisions yet"],
    ["skills", "No skills yet"],
    ["habits", "No your habits yet"],
    ["lessons", "No lessons yet"],
  ])("%s says what lands there when it's empty", async (shelf, title) => {
    await open(shelf);
    expect(page.text()).toContain(title);
  });

  it("says why it can't be read, for one kind or all, and tries again", async () => {
    await open("decisions", { decisions: new Error("x"), lessons: new Error("x") });
    expect(page.text()).toContain("Couldn't load what Valkyrie remembers");
    page.home.answers.decisions = { t: "decisions", decisions: [decision(1, "A")] };
    await page.click("Retry");
    expect(rows()).toEqual(["A"]);
    closePage();
    await open("lessons", { lessons: new Error("x") });
    expect(page.text()).toContain("Couldn't load the lessonsthe daemon didn't answer");
  });

  it("goes by keys: j and k pick, Enter opens, and what's open follows", async () => {
    await open("decisions", { decisions: [decision(1, "A", { updated: SECS }), decision(2, "B")] });
    await page.press("{Enter}");
    expect(detail()).toBeNull();
    await page.press("j{Enter}");
    expect(within(detail()!).getByRole("heading", { name: "A" })).toBeTruthy();
    expect(row(/A/).getAttribute("aria-current")).toBe("true");
    await page.press("jj");
    expect(within(detail()!).getByRole("heading", { name: "B" })).toBeTruthy();
    await page.press("k");
    expect(within(detail()!).getByRole("heading", { name: "A" })).toBeTruthy();
    await page.press("{Escape}");
    expect(detail()).toBeNull();
    expect(page.hash()).toBe("#/memory");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/");
  });

  it("opens one under its row where there's no room beside", async () => {
    await open("decisions", { size: "phone", decisions: [decision(1, "A", { body: "Because." })] });
    await page.click(/#1/);
    expect(document.querySelector(".mem-slot .mem-detail")!.textContent).toContain("Because.");
    expect(within(detail()!).queryByRole("heading", { name: "A" })).toBeNull();
    await page.click(/#1/);
    expect(detail()).toBeNull();
    await page.click("Back");
    expect(page.hash()).toBe("#/memory");
  });

  it("is another machine's when that's picked, and its changes go there", async () => {
    await open("decisions", { box: true, decisions: [decision(1, "A")], reached: [{ what: "login", session: 4, agent: "claude", layers: ["block"], first: SECS - 9, last: SECS - 9 }] }, "box");
    await page.click(/#1/);
    expect(screen.getByRole("link", { name: "login" }).getAttribute("href")).toBe("#/s/4@box");
    await page.click("Pin");
    expect([reviewed(page.box), reviewed()]).toEqual([[[1, { a: "pin" }]], []]);
    await page.drop(page.box);
    expect(rows()).toEqual([]);
    expect(page.text()).toMatch(/box isn't connected|Connecting to box/);
  });
});

describe("a decision in full", () => {
  it("says how it's served, where it came from and whom it reached", async () => {
    await open("decisions", {
      decisions: [decision(3, "Use tokio", {
        body: "It **fits**.", scope: ["crates/**"], supersedes: 1, fresh: { review: "its files changed a lot", confirmed: SECS - 2 * HOUR },
        provenance: { by: "human", session: "s9", commit: "abcdef0123" },
      })],
      reached: [
        { what: "login", session: 4, agent: "claude", layers: ["title", "show"], first: SECS - 90, last: SECS - 90 },
        { what: "3a34", agent: null, layers: ["odd"], first: SECS - 900, last: SECS - 900 },
      ],
    });
    expect(row(/#3/).textContent).toContain("still true?");
    await page.click(/#3/);
    const said = detail()!.textContent!;
    expect(detail()!.querySelector("strong")!.textContent).toBe("fits");
    expect(said).toContain("Applies tocrates/**");
    expect(said).toContain("Still true?its files changed a lot");
    expect(said).toContain("by you · s9 · abcdef0 · confirmed 2h ago · replaced #1");
    expect(said).toContain("Reached 2");
    expect(said).toContain("claude · title at start · read whole · running");
    expect(screen.getByRole("link", { name: "login" }).getAttribute("href")).toBe("#/s/4");
    expect(screen.queryByRole("link", { name: "3a34" })).toBeNull();
  });

  it("says when it reached no one, or why that can't be told", async () => {
    await open("decisions", { decisions: [decision(3, "A")] });
    await page.click(/#3/);
    expect(page.text()).toContain("No session got it in the last 90 days.");
    closePage();
    await open("decisions", { decisions: [decision(3, "A")], reached: new Error("no log") });
    await page.click(/#3/);
    expect(page.text()).toContain("Couldn't load where it was servedno log");
    page.home.answers.served_to = { t: "served_to", sessions: [] };
    await page.click("Retry");
    expect(page.text()).toContain("No session got it");
  });

  it("isn't asked whom it reached when it's a habit, which can't be pinned either", async () => {
    await open("habits", { decisions: [decision(5, "Plainly", { project: "~user" })] });
    await page.click(/#5/);
    expect(page.home.got("served_to")).toEqual([]);
    expect(button("Pin")).toBeNull();
    await page.click("Edit");
    expect(screen.queryByLabelText(/Applies to/)).toBeNull();
    await page.fill(field("Title"), "Say it plainly");
    await page.click("Save");
    expect(reviewed()).toEqual([[5, { a: "edit", title: "Say it plainly", body: "", kind: "decision" }]]);
  });

  it("is pinned and unpinned, and read again after", async () => {
    await open("decisions", { decisions: [decision(3, "A")] });
    await page.click(/#3/);
    page.home.answers.decisions = { t: "decisions", decisions: [decision(3, "A", { pinned: true })] };
    await page.click("Pin");
    expect(page.toast()).toBe("Pinned #3 ✓");
    await page.click("Unpin");
    expect(page.home.got("review").map((m) => [m.action, m.seen])).toEqual([[{ a: "pin" }, SECS - HOUR], [{ a: "unpin" }, SECS - HOUR]]);
  });

  it("is retired on the second press, and brought back", async () => {
    await open("decisions", { decisions: [decision(3, "A")] });
    await page.click(/#3/);
    await page.click("Retire");
    expect(reviewed()).toEqual([]);
    page.home.answers.review = new Error("changed since you read it");
    await page.click("Retire for good?");
    expect(page.toast()).toBe("Couldn't: changed since you read it");
    // Asked twice again.
    expect(button("Retire")).toBeTruthy();
    page.home.answers.review = { t: "done" };
    await page.click("Retire");
    page.home.answers.decisions = { t: "decisions", decisions: [decision(3, "A", { status: "retired" }), decision(4, "B", { status: "superseded", superseded_by: 9 })] };
    await page.click("Retire for good?");
    expect(rows()).toEqual([]);
    await page.click("ended", "radio");
    if (!detail()) await page.click(/#3/);
    expect(button("Retire")).toBeNull();
    await page.click("Restore");
    expect(reviewed().at(-1)).toEqual([3, { a: "restore" }]);
    await page.click(/#4/);
    expect(detail()!.textContent).toContain("replaced by #9");
    expect(button("Restore")).toBeNull();
  });

  it("is reworded, or left as it was", async () => {
    await open("decisions", { decisions: [decision(3, "A", { body: "Why", scope: ["a/**"] })] });
    await page.click(/#3/);
    await page.click("Edit");
    await page.click("Cancel");
    await page.click("Edit");
    await page.fill(field("Title"), " ");
    expect(button("Save")!.disabled).toBe(true);
    await page.fill(field("Title"), "B");
    await page.fill(field("Why"), "Because");
    await page.fill(field(/Applies to/), "x/**, y/**");
    await page.click("gotcha", "radio");
    page.home.answers.review = new Error("changed since");
    await page.click("Save");
    expect(field("Title").value).toBe("B");
    page.home.answers.review = { t: "done" };
    await page.click("Save");
    expect(reviewed().at(-1)).toEqual([3, { a: "edit", title: "B", body: "Because", kind: "gotcha", scope: ["x/**", "y/**"] }]);
    expect(screen.queryByLabelText("Title")).toBeNull();
  });
});

describe("a lesson", () => {
  const lessons = [
    lesson("toolu_013HPCR7xyz", "Quote the path\nIt has spaces.", { stale: "main.rs changed" }, { commit: "abcdef0123" }),
    lesson("toolu_02", "Use rg", { project: "/r/web" }, { session: "none" }),
  ];

  it("says what to do, when it may be out of date, and where it's from", async () => {
    await open("lessons", { lessons });
    expect(rows()).toEqual(["Quote the path", "Use rg"]);
    expect(screen.queryByRole("radio", { name: "ended" })).toBeNull();
    await page.click(/Quote the path/);
    expect(detail()!.textContent).toContain("It has spaces.");
    expect(detail()!.textContent).toContain("main.rs changed");
    expect(detail()!.textContent).toContain("3a345b16:toolu_013HPCR7");
    expect(detail()!.textContent).toContain("in s4 · at abcdef0");
    await page.click(/Use rg/);
    expect(detail()!.textContent).toContain("outside a session");
    await page.click("Close");
    expect(detail()).toBeNull();
    await page.fill(field("Filter by words"), "spaces");
    expect(rows()).toEqual(["Quote the path"]);
  });

  it("is forgotten on the second press, unless it can't be", async () => {
    await open("lessons", { lessons });
    await page.click(/Use rg/);
    await page.click("Forget");
    expect(page.home.got("forget_label")).toEqual([]);
    page.home.answers.forget_label = new Error("busy");
    await page.click("Forget for good");
    expect(page.toast()).toBe("Couldn't: busy");
    page.home.answers.forget_label = { t: "done" };
    page.home.answers.lessons = { t: "lessons", lessons: [lessons[0]] };
    await page.click("Forget");
    await page.click("Forget for good");
    expect(page.home.got("forget_label")[1]).toEqual({ t: "forget_label", cwd: "/r/web", moment: "3a345b16-aaaa:toolu_02" });
    expect(rows()).toEqual(["Quote the path"]);
  });
});

describe("a phone's Memory", () => {
  it("lands on the shelves, with how many each holds", async () => {
    await open(null, { size: "phone", decisions: [decision(1, "A"), decision(2, "B", { kind: "skill" }), decision(3, "C", { status: "retired" })], lessons: [lesson("t", "x")] });
    page.store.useApp.setState({ unreadDocs: 2 });
    await page.pass();
    const link = (name: RegExp) => screen.getByRole("link", { name });
    expect(link(/^Decisions/).textContent).toBe("Decisions1");
    expect(link(/^Skills/).textContent).toBe("Skills1");
    expect(link(/^Policies/).textContent).toBe("Policies0");
    expect(link(/^Lessons/).textContent).toContain("1");
    expect(link(/^Docs/).textContent).toContain("2 unread");
    expect(link(/^Decisions/).getAttribute("href")).toBe("#/memory/decisions");
    await page.click("Back");
    expect(page.hash()).toBe("#/");
  });

  it("is Decisions itself on a desktop", async () => {
    await open(null, { decisions: [decision(1, "A")] });
    expect(rows()).toEqual(["A"]);
  });
});

describe("proposals to review", () => {
  it("are accepted or rejected, with time to undo", async () => {
    await open("decisions", { proposals: [decision(8, "Use tokio", { status: "proposed", body: "Fits.", scope: ["a/**"], supersedes: 2, provenance: { by: "valkyrie", session: "s2" } }), decision(9, "No", { status: "proposed" })] });
    const review = screen.getByRole("region", { name: "Decisions to review" });
    expect(review.textContent).toContain("To review 2");
    expect(review.textContent).toContain("api · s2");
    expect(review.textContent).toContain("applies to a/**");
    expect(review.textContent).toContain("proposed by Valkyrie, from your correction · replaces #2");
    await page.user.click(within(review).getAllByRole("button", { name: "Accept" })[0]);
    await page.pass();
    expect(reviewed()).toEqual([]);
    expect(review.textContent).toContain("To review 1");
    await page.pass(10_000);
    expect(reviewed()).toEqual([[8, { a: "accept" }]]);
    await page.click("Reject");
    await page.pass(10_000);
    expect(reviewed()[1]).toEqual([9, { a: "reject" }]);
    await page.push(page.home, { t: "proposals", items: [] });
    expect(screen.queryByRole("region", { name: "Decisions to review" })).toBeNull();
  });

  it("are accepted as you reword them", async () => {
    await open("decisions", { proposals: [decision(8, "Use tokio", { status: "proposed" })] });
    await page.click("Edit");
    await page.click("skill", "radio");
    await page.fill(field("Title"), "Use smol");
    await page.click("Save & accept");
    expect(reviewed()).toEqual([[8, { a: "revise", title: "Use smol", body: "", kind: "skill", scope: [] }]]);
    expect(button("Accept")).toBeTruthy();
  });

  it("ask whether an old one still holds", async () => {
    const stale = decision(3, "Old", { body: "b", fresh: { review: "its files changed" } });
    await open("skills", { proposals: [stale] });
    expect(page.text()).toContain("its files changed");
    await page.click("Still holds");
    await page.click("Retire");
    expect(reviewed()).toEqual([[3, { a: "confirm" }], [3, { a: "retire" }]]);
  });

  it("offer a scope, as proposed or as you change it", async () => {
    await open("skills", { proposals: [decision(3, "Scoped", { body: "b", proposed_scope: ["a/**", "b/**"] })] });
    expect(field("Applies to").value).toBe("a/** b/**");
    await page.fill(field("Applies to"), "");
    expect(button("Scope it")!.disabled).toBe(true);
    await page.fill(field("Applies to"), "c/**");
    await page.click("Scope it");
    await page.click("Keep everywhere");
    expect(reviewed()).toEqual([[3, { a: "scope", scope: ["c/**"] }], [3, { a: "decline_scope" }]]);
  });

  it("are the picked machine's, and answered there", async () => {
    await open("decisions", { box: true, proposals: [decision(8, "Use tokio", { status: "proposed" })] }, "box");
    expect(page.text()).toContain("api · on box");
    await page.click("Accept");
    await page.pass(10_000);
    expect([reviewed(page.box), reviewed()]).toEqual([[[8, { a: "accept" }]], []]);
  });
});

describe("the Review tab", () => {
  const cards = [
    card(1, "look", {
      quote: "never do that", restated: [{ at: SECS - 50 * HOUR, session: 5, said: "again!" }],
      overridden: { overridden: 2, blocked: 3, flagged: true, said: [{ at: SECS, how: "typed", repo: "api", session: 6, said: "go on" }] },
    }, { body: "Because.", kind: "constraint" }),
    card(2, "due", { past_review: "past its review date" }),
    card(3, "due"),
    card(4, "working", {}, { pinned: true }),
    card(5, "quiet", { quote: "tidy up" }),
  ];
  const names = () => screen.getAllByRole("region").map((r) => r.getAttribute("aria-label"));
  const slot = (id: number) => within([...document.querySelectorAll<HTMLElement>(".review-slot")].find((e) => e.textContent!.includes(`rule ${id}`))!);
  const picked = () => document.querySelector(".review-slot.picked .review-title")?.textContent;

  it("groups them with the evidence on each", async () => {
    await open("review", { cards });
    expect(names()).toEqual(["Needs a look", "Due for a check", "Working", "No evidence either way"]);
    const said = document.querySelector(".review-slot")!.textContent!;
    expect(said).toContain("overridden in 2 of the 3 sessions");
    expect(said).toContain("from “never do that”");
    expect(said).toContain("typed · api, session 6");
    expect(said).toContain("said again, session 5");
    expect(page.text()).toContain("reached 12 sessions in 90 days, read whole in 3 · from “tidy up”");
    expect(slot(4).getByText(/pinned/)).toBeTruthy();
  });

  it("goes by keys: read, keep, pin, retire twice, reword", async () => {
    await open("review", { cards });
    expect(picked()).toBe("rule 1");
    await page.press("{Enter}");
    expect(page.text()).toContain("Because.");
    await page.press("{Enter}");
    expect(page.text()).not.toContain("Because.");
    // A constraint always goes in full: p has nothing to pin, and A keeps no group whole.
    await page.press("pA");
    expect(reviewed()).toEqual([]);
    await page.press("a");
    await page.press("jp");
    expect(reviewed()).toEqual([[1, { a: "confirm" }], [2, { a: "pin" }]]);
    await page.press("x");
    expect(slot(2).getByRole("button", { name: "Retire: sure?" })).toBeTruthy();
    // Moving on disarms it.
    await page.press("jkx");
    expect(reviewed()).toHaveLength(2);
    await page.press("x");
    expect(reviewed()[2]).toEqual([2, { a: "retire" }]);
    await page.press("e");
    expect(field("Title").value).toBe("rule 2");
    // Under the editor the keys do nothing but close it.
    await page.press("a{Escape}");
    expect(screen.queryByLabelText("Title")).toBeNull();
    expect(reviewed()).toHaveLength(3);
    await page.press("{Enter}{Escape}");
    expect(page.hash()).toBe("#/memory");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/");
  });

  it("goes by clicks: each card its own, and a group kept whole", async () => {
    await open("review", { cards });
    await page.user.click(slot(4).getByRole("button", { name: "Unpin" }));
    await page.pass();
    expect(picked()).toBe("rule 4");
    await page.user.click(slot(5).getByRole("button", { name: "Keep" }));
    await page.pass();
    await page.user.click(slot(5).getByRole("button", { name: "Retire" }));
    await page.pass();
    await page.user.click(slot(5).getByRole("button", { name: "Retire: sure?" }));
    await page.pass();
    await page.user.click(slot(1).getByRole("button", { name: "rule 1" }));
    await page.pass();
    expect(page.text()).toContain("Because.");
    await page.user.click(slot(1).getByRole("button", { name: "Reword" }));
    await page.pass();
    await page.fill(field("Title"), "new words");
    page.home.answers.decision_cards = { t: "decision_cards", cards: cards.slice(1) };
    await page.click("Save");
    expect(names()).not.toContain("Needs a look");
    await page.user.click(screen.getAllByRole("button", { name: "Keep all" })[0]);
    await page.pass();
    expect(reviewed().map(([id, a]) => `${id} ${(a as { a: string }).a}`)).toEqual(["4 unpin", "5 confirm", "5 retire", "1 edit", "2 confirm", "3 confirm"]);
    await page.press("A");
    expect(reviewed()).toHaveLength(8);
  });

  it("says when nothing's in use, or why it can't tell", async () => {
    await open("review", { size: "phone" });
    expect(page.text()).toContain("Nothing in use yet");
    await page.press("jax");
    expect(reviewed()).toEqual([]);
    await page.click("Back");
    expect(page.hash()).toBe("#/memory");
    closePage();
    await open("review", { cards: new Error("no log") });
    expect(page.text()).toContain("Couldn't load the reviewno log");
    page.home.answers.decision_cards = { t: "decision_cards", cards };
    await page.click("Retry");
    expect(names()).toHaveLength(4);
  });
});
