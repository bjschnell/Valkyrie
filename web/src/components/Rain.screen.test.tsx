// @vitest-environment happy-dom
// A section's tabs stay under the top bar in every look (#812): the rule that lifts a page
// over the rain took their `sticky`, so they sat on the list below and scrolled away. It
// took the phone composer's `fixed` too.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, it } from "vitest";
import { closePage, openPage, screen, type Size } from "../screen.testkit";
import { setLook } from "../lib/theme";
import { Inbox } from "./Inbox";

// A path from web/, where the tests run: a page has a URL of its own.
const css = readFileSync("src/styles.css", "utf8");

beforeEach(() => void (HTMLCanvasElement.prototype.getContext = (() => null) as never));
afterEach(() => {
  setLook("default");
  document.getElementById("app-css")?.remove();
  closePage();
});

/** Home in this look, with the app's own styles on. */
async function home(look: string, size: Size) {
  const page = await openPage({ size });
  document.head.append(Object.assign(document.createElement("style"), { id: "app-css", textContent: css }));
  setLook(look);
  await page.show(<Inbox />);
  expect(!!document.querySelector(".page > .rain")).toBe(look === "netrunner");
}
const position = (el: Element) => getComputedStyle(el).position;

it.each(["default", "netrunner"])("Home's tabs stick under the bar in %s", async (look) => {
  await home(look, "wide");
  expect(position(screen.getByRole("navigation", { name: "Home" }).parentElement!)).toBe("sticky");
});

it.each(["default", "netrunner"])("a phone's composer stays docked in %s", async (look) => {
  await home(look, "phone");
  expect(position(document.querySelector(".composer-phone")!)).toBe("fixed");
});

it("the page is still lifted over the rain", async () => {
  await home("netrunner", "wide");
  const main = getComputedStyle(screen.getByRole("main"));
  expect([main.position, main.zIndex]).toEqual(["relative", "1"]);
});
