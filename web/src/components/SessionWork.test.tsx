// @vitest-environment happy-dom
// Around a session's screen: what's left of its work and closing it, where it
// got to while you were away, its changes in a pane, and talking to it.
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act } from "@testing-library/react";
import { agent, closePage, openPage, screen, within, type Page } from "../screen.testkit";
import { item } from "../store.testkit";

let page: Page;
const at = (id: number, more: object = {}) => item(id, { number: id, title: `T${id}`, status: "open", boot: 1, ...more });
const mine = (more: object = {}) => at(4, { sessions: [1], ...more });
interface Setup { items?: object[]; info?: Parameters<typeof agent>[1]; box?: boolean }
async function start({ items = [], info = {}, box = false }: Setup) {
  page = await openPage({ box });
  const d = box ? page.box : page.home;
  d.answers.list = { t: "sessions", sessions: [agent(1, info)] };
  await page.pass(5_000);
  await page.push(d, { t: "items", items });
  if (box) page.store.useApp.setState((s) => ({ hosts: { box: { ...s.hosts.box, boot: 1 } } }));
  else page.store.useApp.setState({ boot: 1 });
}

afterEach(() => {
  closePage();
  vi.unstubAllGlobals();
});

describe("the catch-up of a session that waits on you (#761)", () => {
  const NEEDS = { stand: "needs_you", status: { state: "idle" }, wrap: { done: "Drew the page.", you: ["approve the mockups"] } };
  const ITEMS = [mine(), at(5, { blocked_by: [4] })];
  let go = vi.fn();
  const open = async (setup: Setup, to: number | "end" | null = null) => {
    await start(setup);
    go = vi.fn();
    const { SessionWork } = await import("./SessionWork");
    const { UpNextContext } = await import("../lib/needing");
    await page.show(
      <UpNextContext value={{ to, go, on: vi.fn() }}>
        <SessionWork session={1} host={setup.box ? "box" : ""} />
      </UpNextContext>,
    );
  };
  const rows = () => [...document.querySelectorAll(".catch-row")].map((r) => [...r.children].map((c) => c.textContent).join(": "));
  const now = async (info: Parameters<typeof agent>[1]) => {
    await act(async () => page.store.useApp.setState((s) => ({ sessions: s.sessions.map((x) => (x.id === 1 ? ({ ...x, ...agent(1, info) } as typeof x) : x)) })));
    await page.pass();
  };

  it("takes the item line's place, and still opens to its work", async () => {
    await open({ items: ITEMS, info: NEEDS });
    expect(rows()).toEqual(["So far: Drew the page.", "Asks you: approve the mockups", "Frees up: 1 piece: #5 T5"]);
    expect(document.querySelectorAll(".work-line")).toHaveLength(1);
    expect(screen.getByRole("img", { name: /^In progress, stage 2 of 4$/ })).toBeTruthy();
    expect(document.querySelector(".work-tally, .work-state")).toBeNull();
    await page.user.click(screen.getByRole("button", { name: /#4/ }));
    await page.pass();
    expect(screen.getByRole("button", { name: "See in Flow" })).toBeTruthy();
    // Nobody else to go to.
    expect(screen.queryByRole("button", { name: /Skip|Next/ })).toBeNull();
  });

  it("goes once nothing is asked, and the item line is back", async () => {
    await open({ items: ITEMS, info: NEEDS });
    await now({ stand: "working", status: { state: "working" } });
    expect(rows()).toEqual([]);
    expect(document.querySelector(".work-tally")).toBeTruthy();
  });

  it("says it's answered after a typed reply, with the next one a button", async () => {
    await open({ items: [...ITEMS, at(31, { title: "Sort orders", sessions: [2] })], info: NEEDS }, 2);
    expect(page.text()).toContain("Then #31 Sort orders");
    await page.user.click(screen.getByRole("button", { name: "Skip" }));
    expect(go).toHaveBeenCalledTimes(1);
    await page.store.open(1);
    // The terminal saying it has the keyboard is no answer.
    page.store.sendBytes([0x1b, 0x5b, 0x49]);
    expect(page.state().replied).toBeNull();
    await act(async () => void page.store.sendMessage("yes"));
    await now({ stand: "working", status: { state: "working" }, wrap: { ...NEEDS.wrap, was: true } });
    expect(rows()).toEqual(["So far: Drew the page.", "Answered: Its agent is working again", "Frees up: 1 piece: #5 T5"]);
    await page.user.click(screen.getByRole("button", { name: "Next: #31" }));
    expect(go).toHaveBeenCalledTimes(2);
    // Asked again, then stopped with nothing for you.
    await now(NEEDS);
    expect(rows()[1]).toBe("Asks you: approve the mockups");
    await now({ stand: "resting", status: { state: "idle" } });
    expect(rows()).toEqual([]);
  });

  it("offers nobody after the last one", async () => {
    await open({ items: ITEMS, info: NEEDS }, "end");
    expect(screen.getByRole("button", { name: "Skip" })).toBeTruthy();
    expect(page.text()).toContain("Last one");
    await page.store.open(1);
    await act(async () => void page.store.sendMessage("yes"));
    await now({ stand: "working", status: { state: "working" } });
    expect(rows()[1]).toBe("Answered: Its agent is working again");
    expect(screen.queryByRole("button", { name: /Skip|Next/ })).toBeNull();
  });

  it("guesses nothing without a wrap-up or an item", async () => {
    const info = { ...NEEDS, wrap: null, status: { state: "idle", summary: "I think it's done" } };
    await open({ items: ITEMS, info });
    expect(rows()).toEqual(["Frees up: 1 piece: #5 T5"]);
    closePage();
    await open({ info: { stand: "needs_you", status: { state: "needs_input", summary: "Which port?" } } });
    expect(rows()).toEqual(["Asks you: Which port?"]);
    expect(document.querySelector(".work-line")).toBeNull();
    closePage();
    await open({ info });
    expect(page.text()).toBe("");
  });

  it("on another machine is that one's", async () => {
    await open({ items: ITEMS, info: NEEDS, box: true });
    expect(rows()).toHaveLength(3);
  });
});

describe("a session's work", () => {
  const open = async (setup: Setup) => {
    await start(setup);
    const { SessionWork } = await import("./SessionWork");
    await page.show(<SessionWork session={1} host={setup.box ? "box" : ""} />);
  };
  const head = () => screen.getByRole("button", { expanded: undefined, name: /left|clear|Filed/ });
  const rows = () => [...document.querySelectorAll(".work-row")].map((e) => e.textContent);
  const LOTS = [at(1), mine({ parent: 1, blocked_by: [6] }), at(5, { parent: 1, status: "shipped" }), at(6), at(7, { filed_by: [1, 1] })];

  it("is one line that opens to each item left, and stays as you left it", async () => {
    await open({ items: LOTS });
    expect(head().textContent).toContain("#4T4");
    expect(head().textContent).toContain("1 left");
    expect(rows()).toEqual([]);
    await page.user.click(head());
    await page.pass();
    expect(rows()).toEqual(["part of#1T11 of 2 done", "required#6T6ready", "related#7T7ready", "required#5T5shipped"]);
    await page.user.click(screen.getByRole("button", { name: /#6/ }));
    expect(page.hash()).toBe("#/backlog/6");
    await page.user.click(screen.getByRole("button", { name: /part of/ }));
    // Its feature has a page of its own (#752).
    expect(page.hash()).toBe("#/work/features/1");
    const kept = page.local.getItem("valk.sessionWork.open");
    expect(kept).toBe("1");
    await page.turn(<p />);
    const { SessionWork } = await import("./SessionWork");
    await page.turn(<SessionWork session={1} />);
    expect(rows()).toHaveLength(4);
  });

  const inFlow = () => screen.queryByRole("button", { name: "See in Flow" });
  it("offers Flow only for an item under way (#752)", async () => {
    // Merged and not shipped is still in Flow; so is a feature with its orchestrator.
    for (const items of [[mine()], [mine({ pr_merged: true })], [mine(), at(5, { parent: 4 })]]) {
      await open({ items });
      expect(inFlow()).toBeTruthy();
      closePage();
    }
    for (const items of [
      [mine({ status: "shipped" })],
      [mine({ status: "dropped" })],
      [at(7, { filed_by: [1, 1] })],
      // Flow leaves out a closed feature's pieces.
      [at(1, { status: "shipped" }), mine({ parent: 1 })],
    ]) {
      await open({ items });
      expect(document.querySelector(".work")).toBeTruthy();
      expect(inFlow()).toBeNull();
      closePage();
    }
    await open({ items: [mine()] });
  });

  it("goes by keys once open", async () => {
    await open({ items: LOTS });
    await page.user.click(head());
    await page.pass();
    const buttons = [...document.querySelectorAll<HTMLElement>(".work-row")];
    buttons[0].focus();
    const pageKeys: string[] = [];
    window.addEventListener("keydown", (e) => pageKeys.push(e.key));
    await page.press("jj{ArrowDown}j");
    expect(document.activeElement).toBe(buttons[3]);
    await page.press("k{ArrowUp}x");
    expect(document.activeElement).toBe(buttons[1]);
    expect(pageKeys).toEqual(["x"]);
    await page.press("{Escape}");
    expect(rows()).toEqual([]);
  });

  it("isn't there without any, and says what it only filed", async () => {
    await open({ items: [at(4)] });
    expect(page.text()).toBe("");
    closePage();
    await open({ items: [at(7, { filed_by: [1, 1], status: "shipped" })] });
    expect(head().textContent).toContain("Filed in this sessionall clear");
  });

  it("on another machine is that one's", async () => {
    await open({ items: [mine(), at(6, { filed_by: [1, 1] })], box: true });
    await page.user.click(head());
    await page.pass();
    await page.user.click(screen.getByRole("button", { name: /related/ }));
    expect(page.hash()).toBe("#/backlog/6@box");
    // Flow shows the picked machine's.
    await page.user.click(screen.getByRole("button", { name: "See in Flow" }));
    expect([page.hash(), page.store.useApp.getState().picked]).toEqual(["#/work", "box"]);
  });

  describe("closing it", () => {
    const close = (work: object | null, state = "review_ready") => ({ status: { state }, work: work && { line: "", close: work } });
    const acts = () => page.home.got("close_out").map((m) => m.act);

    it("takes one tap when nothing is left", async () => {
      await open({ items: [mine()], info: close({ kind: "clear" }) });
      expect(page.text()).toContain("Nothing left");
      page.home.answers.close_out = new Error("it's busy");
      await page.click("Close");
      expect(page.toast()).toBe("it's busy");
      expect(page.hash()).toBe("");
      page.home.answers.close_out = { t: "text", text: "closed s1" };
      await page.click("Close");
      expect(page.toast()).toBe("Closed s1");
      expect(page.hash()).toBe("#/");
      expect(acts()).toEqual(["close", "close"]);
    });

    it("offers the next piece, or its item back, or closing anyway on a second tap", async () => {
      await open({ items: [mine()], info: close({ kind: "left", left: [5, 6, 7, 8, 9], next: 5, back: 4 }) });
      expect(page.text()).toContain("5 left: #5 #6 #7 +2");
      page.home.holding = true;
      await page.click("Continue #5");
      expect(screen.getByRole<HTMLButtonElement>("button", { name: "Return to backlog" }).disabled).toBe(true);
      page.home.release();
      await page.pass();
      expect(page.hash()).toBe("");
      await page.click("Close anyway");
      expect(acts()).toEqual(["continue"]);
      await page.user.tab();
      await page.pass();
      await page.click("Close anyway");
      await page.click("Tap again to close");
      expect(page.hash()).toBe("#/");
      await page.click("Return to backlog");
      expect(acts()).toEqual(["continue", "close", "return"]);
    });

    it("isn't offered mid-turn, nor what isn't there", async () => {
      await open({ items: [mine()], info: close({ kind: "clear" }, "working") });
      expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
      closePage();
      await open({ items: [mine()], info: close({ kind: "left", left: [5] }) });
      expect(page.text()).toContain("1 left: #5");
      expect(screen.queryByRole("button", { name: /Continue|Return/ })).toBeNull();
    });
  });
});

describe("where it got to", () => {
  const ended = (more: object = {}) => ({ status: { state: "review_ready", seen: false, summary: "Wrote the tests" }, ...more });
  const open = async (setup: Setup) => {
    await start(setup);
    const { ReentryCard } = await import("./ReentryCard");
    await page.show(<ReentryCard id={1} host={setup.box ? "box" : ""} />);
  };
  const card = () => screen.queryByRole("note");

  it("is said over a turn that ended unseen, until you type", async () => {
    await open({ items: [mine()], info: ended({ wrap: { stage: "in-pr", done: "opened #12", left: [], you: ["merge #12"], at_ms: 1 } }) });
    expect([...card()!.querySelectorAll("p")].map((p) => p.textContent)).toEqual(["Goal#4 T4", "Got toin-pr · opened #12", "Needsyou: merge #12 · only #4 left"]);
    // Being seen, or a held Shift, doesn't take it away.
    page.home.answers.list = { t: "sessions", sessions: [agent(1, ended({ status: { state: "review_ready", seen: true } }))] };
    await page.pass(5_000);
    await page.press("{Shift}");
    expect(card()).toBeTruthy();
    await page.press("a");
    expect(card()).toBeNull();
  });

  it("goes when a phone types, or a new turn begins", async () => {
    await open({ info: ended() });
    expect(card()!.textContent).toContain("Wrote the tests");
    await act(async () => void window.dispatchEvent(new Event("input")));
    expect(card()).toBeNull();
    closePage();
    await open({ info: ended() });
    await page.push(page.home, { t: "queue", items: [] });
    page.home.answers.list = { t: "sessions", sessions: [agent(1)] };
    await page.pass(5_000);
    expect(card()).toBeNull();
  });

  it("isn't for a turn you saw end, one still going, or with nothing to say", async () => {
    for (const info of [ended({ status: { state: "review_ready", seen: true, summary: "x" } }), { status: { seen: false } }, ended({ status: { state: "idle", seen: false } })]) {
      await open({ info });
      expect(card()).toBeNull();
      closePage();
    }
  });
});

describe("its changes, in a pane", () => {
  const file = (path: string, more: object = {}) => ({ path, status: "modified", added: 2, removed: 1, binary: false, cut: false, patch: "@@ -4,1 +4,1 @@\n-old\n+new", ...more });
  const diff = (files: object[], more: object = {}) => ({ body: { root: "/r", branch: "fix-login", files, omitted: 0, ...more } });
  const did: string[] = [];
  const open = async (reply: object = diff([file("a.ts"), file("b.ts")]), host = "") => {
    did.length = 0;
    page = await openPage({ box: !!host });
    await page.pass(5_000);
    page.http[host ? `/hosts/${host}/api/review/1` : "/api/review/1"] = reply;
    const { SessionDiff } = await import("./SessionDiff");
    const draw = (turn: string) => <SessionDiff session={1} host={host} turn={turn} onClose={() => did.push("close")} onDocs={() => did.push("docs")} />;
    await page.show(draw("working"));
    return draw;
  };
  const head = (name: string) => screen.getByRole("button", { name: new RegExp(`^[MADRU] ${name}`) });
  const isOpen = (name: string) => head(name).getAttribute("aria-expanded") === "true";
  const reads = () => page.asked.filter((a) => a.path.endsWith("/api/review/1")).length;

  it("lists its files with their totals, and reads them again as it works", async () => {
    const draw = await open();
    expect(page.text()).toContain("Changesfix-login+4−2");
    expect([isOpen("a.ts"), isOpen("b.ts")]).toEqual([true, true]);
    const before = reads();
    await page.pass(5_000);
    expect(reads()).toBe(before + 1);
    page.http["/api/review/1"] = diff([file("a.ts")], { omitted: 1 });
    await page.turn(draw("review_ready"));
    expect(reads()).toBe(before + 2);
    expect(page.text()).toContain("1 more file not shown");
    // A read that fails keeps what it had.
    page.http["/api/review/1"] = { status: 500, body: "git is locked" };
    await page.pass(5_000);
    expect(head("a.ts")).toBeTruthy();
    expect(page.text()).not.toContain("git is locked");
  });

  it("goes by keys", async () => {
    await open();
    await page.press("jj{Enter}");
    expect([isOpen("a.ts"), isOpen("b.ts")]).toEqual([true, false]);
    await page.press("k{Enter}");
    expect(isOpen("a.ts")).toBe(false);
    const pageKeys: string[] = [];
    window.addEventListener("keydown", (e) => pageKeys.push(e.key));
    await page.press("{Enter}CD{Escape}{Control>}j{/Control}x");
    expect(isOpen("a.ts")).toBe(true);
    expect(pageKeys).toEqual(["Control", "j", "x"]);
    await page.press("{Enter}{Enter}");
    expect([isOpen("a.ts"), isOpen("b.ts")]).toEqual([true, false]);
    expect(did).toEqual(["close", "docs", "close"]);
    // Enter on a control is the control's.
    screen.getByRole("button", { name: "Close" }).focus();
    await page.press("{Enter}");
    expect(did).toHaveLength(4);
    expect(isOpen("a.ts")).toBe(true);
    (document.activeElement as HTMLElement).blur();
    document.body.insertAdjacentHTML("beforeend", "<input id=other><dialog open></dialog>");
    await page.press("{Escape}");
    document.querySelector("dialog")!.remove();
    document.querySelector<HTMLElement>("#other")!.focus();
    await page.press("{Escape}");
    expect(did).toHaveLength(4);
    document.querySelector("#other")!.remove();
  });

  it("keeps the files you closed closed, and a pick on a file, as it reads again", async () => {
    await open();
    await page.press("{Enter}j");
    page.http["/api/review/1"] = diff([file("a.ts")]);
    await page.pass(5_000);
    expect(isOpen("a.ts")).toBe(false);
    await page.press("{Enter}");
    expect(isOpen("a.ts")).toBe(true);
  });

  it("keeps them all closed when you closed the last one, and opens the first changes to come", async () => {
    const draw = await open(diff([]));
    page.http["/api/review/1"] = diff([file("a.ts"), file("b.ts")]);
    await page.pass(5_000);
    expect([isOpen("a.ts"), isOpen("b.ts")]).toEqual([true, true]);
    await page.press("{Enter}j{Enter}");
    await page.pass(5_000);
    await page.turn(draw("review_ready"));
    expect([isOpen("a.ts"), isOpen("b.ts")]).toEqual([false, false]);
  });

  it("isn't read while the page is hidden", async () => {
    await open();
    const before = reads();
    const seen = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    await page.pass(10_000);
    expect(reads()).toBe(before);
    seen.mockRestore();
  });

  it("says when there are none, no repository, or why not", async () => {
    await open(diff([]));
    expect(page.text()).toContain("No changes since the last commit.");
    closePage();
    await open({ status: 400, body: "not a git repository" });
    expect(page.text()).toContain("This session's folder isn't a git repository.");
    closePage();
    await open({ status: 500, body: "no disk" });
    expect(page.text()).toContain("Couldn't read the diff: no disk");
  });

  it("comes from its own machine", async () => {
    await open(diff([file("far.ts")], { omitted: 3 }), "box");
    expect(head("far.ts")).toBeTruthy();
    expect(page.text()).toContain("3 more files not shown");
    await page.click("Close");
    expect(did).toEqual(["close"]);
  });
});

describe("the mic", () => {
  let heard: { onresult: (e: object) => void; onerror: (e: object) => void; onend: () => void; stop: () => void } | null;
  const open = async (listens = true) => {
    heard = null;
    page = await openPage();
    vi.stubGlobal("isSecureContext", true);
    if (listens) vi.stubGlobal("SpeechRecognition", class { start() { heard = this as never; } stop() { (this as never as { onend: () => void }).onend(); } });
    const { MicButton } = await import("./Mic");
    function Field() {
      const [text, setText] = useState("Fix");
      return <><MicButton value={text} onChange={setText} /><p>said: {text}</p></>;
    }
    await page.show(<Field />);
  };
  const hear = async (...said: [string, boolean][]) => {
    act(() => heard!.onresult({ resultIndex: 0, results: said.map(([transcript, isFinal]) => Object.assign([{ transcript }], { isFinal })) }));
    await page.pass();
  };

  it("adds what you say to what was there, until tapped again", async () => {
    await open();
    await page.click("Dictate");
    expect(screen.getByRole("button", { name: "Stop dictating" }).getAttribute("aria-pressed")).toBe("true");
    await hear(["the lock", true], ["and", false]);
    expect(page.text()).toBe("said: Fix the lock and");
    await page.click("Stop dictating");
    expect(screen.getByRole("button", { name: "Dictate" })).toBeTruthy();
    expect(page.toast()).toBeUndefined();
  });

  it.each([["not-allowed", "Allow the microphone to dictate"], ["network", "Dictation stopped: network"], ["no-speech", undefined]])("says why it stopped: %s", async (error, said) => {
    await open();
    await page.click("Dictate");
    act(() => (heard!.onerror({ error }), heard!.onend()));
    await page.pass();
    expect(page.toast()).toBe(said);
    expect(screen.getByRole("button", { name: "Dictate" })).toBeTruthy();
  });

  it("stops listening when its field goes, and isn't offered where nothing listens", async () => {
    await open();
    await page.click("Dictate");
    const stopped = vi.spyOn(heard!, "stop");
    await page.turn(<p />);
    expect(stopped).toHaveBeenCalled();
    closePage();
    vi.unstubAllGlobals();
    await open(false);
    expect(within(document.body).queryByRole("button")).toBeNull();
  });
});
