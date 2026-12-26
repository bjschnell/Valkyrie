// @vitest-environment happy-dom
// What the page does as it loads, around the app itself.
import { act } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { closePage, openPage, type Page } from "./screen.testkit";

let page: Page;
let told: ((e: { data?: unknown }) => void)[];
let view: { height: number; width: number; scale: number; offsetTop: number; addEventListener: (t: string, f: () => void) => void };
let fits: Set<() => void>;
const fit = (to: Partial<typeof view>) => (Object.assign(view, to), fits.forEach((f) => f()));
const root = document.documentElement;
const height = () => root.style.getPropertyValue("--app-height");
const keyboard = () => root.classList.contains("keyboard");

async function load(hash = "", keep: Record<string, string> = {}) {
  page = await openPage({ size: "phone" });
  page.http["/api/themes"] = { body: [] };
  for (const [k, v] of Object.entries(keep)) page.local.setItem(k, v);
  location.hash = hash;
  const at = document.createElement("div");
  at.id = "root";
  document.body.append(at);
  await act(() => import("./main"));
  await page.pass(100);
}

beforeEach(() => {
  told = [];
  fits = new Set();
  view = { height: 800, width: 390, scale: 1, offsetTop: 0, addEventListener: (_, f) => fits.add(f) };
  vi.stubGlobal("visualViewport", view);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { register: vi.fn(async () => {}), getRegistration: async () => undefined, addEventListener: (_: string, f: (typeof told)[0]) => told.push(f) } });
});
afterEach(() => {
  closePage();
  document.getElementById("root")?.remove();
  delete (navigator as { serviceWorker?: unknown }).serviceWorker;
  root.classList.remove("keyboard");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("draws the app, where this browser opens it", async () => {
  await load("", { "valk.openOn": "chat" });
  expect(page.hash()).toBe("#/chat");
  expect(document.querySelector("#root h1")!.textContent).toContain("Chat");
});

it("goes where a tapped notification says", async () => {
  await load("#/settings");
  told[0]({ data: { t: "open", url: "/#/s/4" } });
  expect(page.hash()).toBe("#/s/4");
  told[0]({ data: { t: "else", url: "/#/s/5" } });
  told[0]({});
  expect(page.hash()).toBe("#/s/4");
  told[0]({ data: { t: "open", url: "/" } });
  expect(page.hash()).toBe("#/");
});

it("fits what's left above the keyboard", async () => {
  await load("#/settings");
  expect([height(), keyboard()]).toEqual(["800px", false]);
  // The browser's own bar, not the keyboard.
  fit({ height: 700 });
  expect([height(), keyboard()]).toEqual(["700px", false]);
  fit({ height: 450 });
  expect([height(), keyboard()]).toEqual(["450px", true]);
  // Pinched, it's the zoom that's smaller.
  fit({ height: 300, scale: 2 });
  expect(height()).toBe("450px");
  // Turned: short, but no keyboard.
  fit({ height: 390, width: 800, scale: 1 });
  expect([height(), keyboard()]).toEqual(["390px", false]);
});

it("keeps a full-height page where it is, and lets the others scroll", async () => {
  await load("#/settings");
  const scrolled = vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  fit({ offsetTop: 40 });
  expect(scrolled).not.toHaveBeenCalled();
  const full = document.createElement("div");
  full.className = "launcher-page";
  document.body.append(full);
  fit({ offsetTop: 0 });
  expect(scrolled).not.toHaveBeenCalled();
  fit({ offsetTop: 40 });
  expect(scrolled).toHaveBeenCalledWith(0, 0);
  full.remove();
});
