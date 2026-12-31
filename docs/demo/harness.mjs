// What the web app's demo pictures share: the built app (web/dist) in a headless
// browser, with a stand-in daemon on its WebSocket and made-up answers to its
// fetches. No pairing, no live agents, nothing of yours on screen.

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { extname, join } from "node:path";

const require = createRequire(join(process.cwd(), "/"));
const { chromium } = (() => {
  try {
    return require("playwright");
  } catch {
    return require("playwright-core");
  }
})();

const dist = new URL("../../web/dist/", import.meta.url).pathname;
export const ORIGIN = "http://valk.test";

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".json": "application/json", ".webmanifest": "application/manifest+json" };

export const launch = () => chromium.launch(process.env.CHROMIUM ? { executablePath: process.env.CHROMIUM } : {});

/** A browser context that serves the app. `daemon` takes its WebSocket, and `api`
 * maps a path to what it answers (a route's `fulfill` options); others are a 404.
 * `hosts` are other machines this one is paired with: a daemon for each name. */
export async function appContext(browser, { daemon, api = {}, hosts = {}, ...options }) {
  const context = await browser.newContext({ deviceScaleFactor: 2, colorScheme: "dark", serviceWorkers: "block", ...options });
  await context.addInitScript((names) => {
    localStorage.setItem("valk.token", "demo");
    for (const name of names) localStorage.setItem(`valk.host.${name}`, "demo");
  }, Object.keys(hosts));
  await context.route(`${ORIGIN}/**`, (route) => {
    const path = new URL(route.request().url()).pathname;
    if (api[path]) return route.fulfill(api[path]);
    if (path.startsWith("/api/")) return route.fulfill({ status: 404, body: "" });
    const file = join(dist, path === "/" ? "index.html" : path);
    try {
      return route.fulfill({ body: readFileSync(file), contentType: TYPES[extname(file)] ?? "application/octet-stream" });
    } catch {
      return route.fulfill({ body: readFileSync(join(dist, "index.html")), contentType: "text/html" });
    }
  });
  await context.routeWebSocket("ws://valk.test/ws", daemon);
  for (const [name, far] of Object.entries(hosts)) await context.routeWebSocket(`ws://valk.test/hosts/${name}/ws`, far);
  return context;
}

/** Cuts `src` to rounded corners of `radius`, on a transparent background. */
export function round(src, dst, radius) {
  const [w, h] = execFileSync("magick", ["identify", "-format", "%w %h", src], { encoding: "utf8" }).split(" ").map(Number);
  execFileSync("magick", [
    src,
    "(", "-size", `${w}x${h}`, "xc:none", "-fill", "white", "-draw", `roundrectangle 0,0 ${w - 1},${h - 1} ${radius},${radius}`, ")",
    "-alpha", "set", "-compose", "DstIn", "-composite", dst,
  ]);
  return dst;
}
