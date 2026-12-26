import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { JobView, RunReport } from "../proto";

// A server render has no subscriptions: the store just says what it holds now.
vi.mock("react", async (real) => ({
  ...(await real<typeof import("react")>()),
  useSyncExternalStore: (_: unknown, now: () => unknown) => now(),
}));

const report = (over: Partial<RunReport> = {}): RunReport => ({
  id: 1,
  job: "mail",
  session: 4,
  started: 100,
  cwd: "/home/u",
  agent: "claude",
  ok: true,
  message: "Three **new** mails.",
  at_ms: 160_000,
  read: true,
  push: "on_failure",
  place: "project",
  ...over,
});

const mail = { job: { name: "mail" }, last: null } as unknown as JobView;

let store: typeof import("../store");
let view: typeof import("./Reports");
beforeAll(async () => {
  vi.stubGlobal("localStorage", { getItem: () => null, setItem() {}, removeItem() {} });
  vi.stubGlobal("location", { hash: "", pathname: "/", search: "", host: "x", protocol: "http:" });
  const el = () => ({ dataset: {}, style: { setProperty() {}, removeProperty() {} }, setAttribute() {}, content: "" });
  vi.stubGlobal("document", {
    documentElement: el(),
    querySelector: el,
    querySelectorAll: () => [],
    addEventListener() {},
    removeEventListener() {},
  });
  vi.stubGlobal("getComputedStyle", () => ({ getPropertyValue: () => "" }));
  // A wide screen: the list, and the open session beside it.
  vi.stubGlobal("window", {
    innerWidth: 1500,
    matchMedia: () => ({ matches: true, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
  });
  store = await import("../store");
  view = await import("./Reports");
});

/** Report 1's page, as `r` left it, with `jobs` scheduled. */
const page = (r: RunReport, jobs: JobView[] = [mail]) => {
  Object.assign(store.useApp.getInitialState(), { reports: [r], jobs, sessions: [] });
  return renderToStaticMarkup(createElement(view.ReportView, { id: 1 }));
};
const primary = (html: string) =>
  [...html.matchAll(/<button class="primary"[^>]*>(.*?)<\/button>/g)].map((m) => m[1]);

describe("a report's page", () => {
  it("renders an agent's message as markdown, with Reply as the one primary button", () => {
    const html = page(report());
    expect(html).toContain("Done");
    expect(html).toContain("<strong>new</strong>");
    expect(html).toContain('<dd class="mono">/home/u</dd>');
    expect(primary(html)).toEqual(["Reply"]);
  });

  it("shows a failed command's output as printed, with Run again as the primary button", () => {
    const html = page(report({ agent: "generic", ok: false, why: "exited 1", message: "# not a heading\n**raw**" }));
    expect(html).toContain("Failed: exited 1");
    expect(html).toContain("# not a heading\n**raw**</pre>");
    expect(primary(html)).toEqual(["Run again"]);
  });

  it("offers no job buttons for a run that has no job here", () => {
    const html = page(report({ ok: false, why: "exited 1" }), []);
    expect(html).not.toContain("Run again");
    expect(html).not.toContain("Open job");
    expect(primary(html)).toEqual(["Reply"]);
  });

  it("says when the run left no message", () => {
    expect(page(report({ message: "" }))).toContain("The run left no message.");
  });
});
