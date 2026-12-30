// @vitest-environment happy-dom
// One word and one color per state (#688): the same item, on Backlog, Flow and Features.
import { afterEach, expect, it } from "vitest";
import { agent, closePage, openPage } from "../screen.testkit";
import { item } from "../store.testkit";
import { readFileSync } from "node:fs";

afterEach(closePage);

// A path from web/, where the tests run: a page has a URL of its own.
const css = readFileSync("src/styles.css", "utf8");

/** The token a class sets `--state` to. */
const color = (name: string) => new RegExp(`\\.${name}\\b[^{}]*\\{ --state: var\\(--([\\w-]+)\\)`).exec(css)?.[1];
const cls = (el: Element, prefix: string) => [...el.classList].find((c) => c.startsWith(prefix) && c !== "flow-line")!;

const pr = "https://github.com/u/api/pull/9";
const stalled = { stage: "building", side: "stalled", line: "stalled: uncommitted changes" };
const live = (state: string, more: object = {}) => agent(7, { status: { state }, ...more });
it.each([
  // Finished, with no pull request: its agent there, then gone.
  ["to review", "idle", {}, live("review_ready")],
  ["to review", "idle", {}, live("idle")],
  ["to review", "idle", {}, null],
  // Ended partway.
  ["stopped", "interrupted", {}, live("interrupted")],
  ["stopped", "interrupted", {}, live("stale")],
  ["stopped", "interrupted", {}, live("review_ready", { work: stalled })],
  ["stopped", "interrupted", { pr, pr_closed: true }, null],
  ["stopped", "interrupted", { stopped: "interrupted" }, null],
  ["merged", "done", { pr, pr_merged: true }, null],
  ["running", "working", {}, live("working")],
  ["blocked", "blocked", {}, live("blocked")],
  ["needs you", "needs", {}, live("needs_input")],
] as const)("%s, in %s, on all three", async (word, token, more, session) => {
  const page = await openPage({ size: "wide" });
  page.home.answers.list = { t: "sessions", sessions: session ? [session] : [] };
  page.home.answers.supervisor_watch = { t: "supervisor_watch", prs: [], on: true };
  await page.pass(5_000);
  const spike = item(2, { title: "Spike", kind: "spike", project: "/r/api", parent: 1, sessions: [7], boot: 1, ...more });
  await page.push(page.home, { t: "items", items: [item(1, { title: "Whole", project: "/r/api", boot: 1 }), spike] });
  page.store.useApp.setState({ boot: 1 });

  const { Backlog } = await import("./Backlog");
  await page.show(<Backlog />);
  const row = [...document.querySelectorAll(".item-row")].find((r) => r.textContent!.includes("Spike"))!;
  const tag = row.querySelector(".state-tag")!;
  // The lane's heading says it for the card (#724).
  if (word === "to review") expect([tag, row.closest(".lane")!.getAttribute("aria-label")]).toEqual([null, "In review"]);
  else expect([tag.textContent, color(cls(tag, "state-text-"))]).toEqual([word, token]);

  const { Work } = await import("./Work");
  await page.show(<Work tab="features" />);
  const piece = document.querySelector(".track-row .piece-word")!;
  expect([piece.textContent, color([...piece.classList].find((c) => c !== "piece-word")!)]).toEqual([word, token]);

  await page.show(<Work tab="flow" />);
  const line = document.querySelector('.flow-branch[data-item="2"] .flow-line')!;
  const said = word === "needs you" ? "you" : word;
  expect(line.textContent!.replace(/^[\w ]+\. /, "").toLowerCase().startsWith(said)).toBe(true);
  expect(color(cls(line, "flow-"))).toBe(token);
  // The marker Features has for it.
  if (word === "to review") expect(document.querySelector('.flow-branch[data-item="2"] .here .flow-core')).toBeTruthy();
});
