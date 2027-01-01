// @vitest-environment happy-dom
// Settings: this browser's own choices, notifications, a code for another
// device, and the daemon's web server, updates and reviews, here or on another
// machine.
import { afterEach, describe, expect, it } from "vitest";
import { closePage, NOON, openPage, pickWord, screen, within, type Page, type Size } from "../screen.testkit";

const WEB = { run: "running", on: true, listen: "127.0.0.1:8790", url: null, default_url: "https://me.ts.net", host: { on: false, port: 7900, addrs: [], note: null } };

let page: Page;
interface Setup {
  size?: Size;
  box?: boolean;
  web?: object | Error;
  updates?: object | Error;
  reviews?: string | Error;
}
/** Set at once: what the daemon says from now on. */
function says({ web = {}, updates = {}, reviews = "off" }: Setup, d = page.home) {
  d.answers.web_server_config = web instanceof Error ? web : { t: "web_server_state", state: { ...WEB, ...web } };
  d.answers.follow_main = updates instanceof Error ? updates : { t: "follow_main", state: { on: false, install: "stable", status: null, ...updates } };
  d.answers.piece_reviews = reviews instanceof Error ? reviews : { t: "text", text: reviews };
}
async function open(setup: Setup = {}, host = "") {
  page = await openPage({ size: setup.size, box: setup.box });
  for (const d of [page.home, page.box]) {
    says(setup, d);
    d.answers.chat_settings = new Error("not here");
  }
  await page.pass(5_000);
  if (host) page.store.pickHost(host);
  const { Settings } = await import("./Settings");
  await page.show(<Settings />);
}
const section = (name: string) => screen.getByRole("heading", { name }).closest("section")!;
const row = (name: string | RegExp, role = "switch") => screen.getByRole<HTMLButtonElement>(role, { name });
const on = (name: string | RegExp, role = "switch") => row(name, role).getAttribute("aria-checked") === "true";
const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name);
/** What was changed, without the asking every two seconds. */
const changed = (t = "web_server_config", d = page.home) => d.got(t).map(({ t: _, ...m }) => m).filter((m) => Object.keys(m).length);

afterEach(closePage);

describe("the page", () => {
  it("opens with notifications, updates and adding a device, then the looks", async () => {
    await open();
    page.store.useApp.setState({ push: "off" });
    await page.pass();
    const heads = screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent);
    expect(heads.slice(0, 5)).toEqual(["Notifications off", "Updates", "Add a device", "Look", "Open on"]);
    expect(within(section("Updates")).queryByRole("combobox")).toBeNull();
  });
});

describe("this browser's own", () => {
  it("picks a look, and what the app opens on", async () => {
    await open();
    await page.click(/^Nord/, "radio");
    expect([on(/^Nord/, "radio"), on(/^Dracula/, "radio")]).toEqual([true, false]);
    expect(document.documentElement.dataset.theme).toBe("nord");
    await page.click(/^Dracula/, "radio");
    expect(document.documentElement.dataset.theme).toBeUndefined();
    expect(on(/^Home/, "radio")).toBe(true);
    // One machine: nothing says which.
    expect(screen.queryByRole("heading", { name: "Daemon" })).toBeNull();
    await page.click(/^Chat/, "radio");
    expect([on(/^Home/, "radio"), on(/^Chat/, "radio")]).toEqual([false, true]);
    expect((await import("../lib/openOn")).openOn()).toBe("chat");
  });

  it("pops up agents' proposals, or not", async () => {
    await open();
    const { proposalPopups } = await import("../lib/proposals");
    expect(on(/Pop up new ones/)).toBe(proposalPopups());
    const was = proposalPopups();
    await page.click(/Pop up new ones/, "switch");
    expect([on(/Pop up new ones/), proposalPopups()]).toEqual([!was, !was]);
  });

  it("is left with q, Escape or Back", async () => {
    await open();
    for (const leave of [() => page.press("q"), () => page.press("{Escape}"), () => page.click("Back")]) {
      location.hash = "#/settings";
      await leave();
      expect(page.hash()).toBe("#/");
    }
  });
});

describe("notifications", () => {
  const set = async (state: object) => {
    page.store.useApp.setState(state);
    await page.pass();
  };

  it("say what each state means, with what can be done about it", async () => {
    await open();
    await set({ push: "off" });
    expect(within(section("Notifications off")).getByRole("button", { name: "Turn on" })).toBeTruthy();
    await set({ pushBusy: true });
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Turning on…" }).disabled).toBe(true);
    for (const [push, said] of [
      ["denied", "blocked for Valkyrie"],
      ["install-first", "Add to Home Screen"],
      ["needs-https", "tailscale serve"],
      ["desktop-app", "The desktop app notifies you itself"],
      ["unsupported", "can't receive notifications"],
    ]) {
      await set({ push });
      expect(section("Notifications off").textContent).toContain(said);
      expect(within(section("Notifications off")).queryByRole("button")).toBeNull();
    }
    await set({ push: "unknown" });
    expect(screen.queryByRole("heading", { name: /Notifications/ })).toBeNull();
  });

  it("send a test and turn off once they're on", async () => {
    await open();
    await set({ push: "on" });
    page.http["/api/push/test"] = { body: { sent: 1, errors: [] } };
    await page.click("Send a test");
    expect(page.toast()).toContain("Sent.");
    await page.click("Turn off");
    expect(page.toast()).toBe("Notifications off");
    expect(section("Notifications off")).toBeTruthy();
  });

  it("say which device's are being refused, since when and why", async () => {
    const refused = { device: "Sam's iPhone", count: 119, since_ms: NOON - 86_400_000, last_ms: NOON, why: "400 Bad Request: BadWebPushTopic" };
    await open({ web: { push_refused: [refused] } });
    const { when } = await import("../lib/jobs");
    await set({ push: "on" });
    const said = () => section("Notifications on").textContent;
    expect(said()).toContain(
      `119 notifications to Sam's iPhone were refused since ${when(refused.since_ms)}. The last, ${when(NOON)}: 400 Bad Request: BadWebPushTopic`,
    );
    // A test that arrives doesn't hide them; one refused counts at once.
    page.http["/api/push/test"] = { body: { sent: 0, errors: ["push service said 400"] } };
    says({ web: { push_refused: [{ ...refused, count: 120 }] } });
    await page.click("Send a test");
    expect(said()).toContain("120 notifications to Sam's iPhone");
  });

  it("offer to install the app when the browser can", async () => {
    await open();
    await set({ push: "off", canInstall: true });
    await page.click("Install app");
    expect(screen.queryByRole("button", { name: "Install app" })).toBeNull();
  });

  it("are hinted at once on Home, until you say not now", async () => {
    page = await openPage();
    const { NotifyHint } = await import("./Notify");
    page.store.useApp.setState({ push: "on" });
    await page.show(<NotifyHint />);
    expect(page.text()).toBe("");
    await set({ push: "install-first" });
    expect(page.text()).toContain("Add to Home Screen");
    await set({ push: "off" });
    expect(screen.getByRole("button", { name: "Turn on" })).toBeTruthy();
    await page.click("Not now");
    expect(page.text()).toBe("");
    expect(page.local.getItem("valk.pushHint")).toBe("no");
    // Nor the next time the page opens.
    const again = await import("./Notify");
    await page.turn(<p />);
    await page.turn(<again.NotifyHint />);
    expect(page.text()).toBe("");
  });
});

describe("a code for another device", () => {
  const code = (id: string, secs = 90) => ({ body: { code: "KQ7-4M2", id, expires_unix: NOON / 1000 + 5 + secs } });
  const about = () => section("Add a device").textContent!;

  it("is shown, counted down, and says who used it", async () => {
    await open();
    page.http["/api/pair/code"] = code("a/b");
    page.http["/api/pair/code/a%2Fb"] = { body: { state: "open" } };
    await page.click("Show a code");
    expect(screen.getByLabelText("Code KQ7-4M2")).toBeTruthy();
    expect(about()).toMatch(/for 1:\d\d/);
    expect(within(section("Add a device")).queryByRole("button")).toBeNull();
    const at = about();
    await page.pass(3_000);
    expect(about()).not.toBe(at);
    page.http["/api/pair/code/a%2Fb"] = { body: { state: "paired", device: "Phone" } };
    await page.pass(2_000);
    expect(about()).toContain("Paired Phone.");
    // Nothing more to ask.
    const asked = page.asked.length;
    await page.pass(10_000);
    expect(page.asked.filter((a) => a.path.includes("/pair/code/"))).toHaveLength(page.asked.slice(0, asked).filter((a) => a.path.includes("/pair/code/")).length);
    page.http["/api/pair/code"] = code("c", 200);
    await page.click("New code");
    expect(screen.getByLabelText("Code KQ7-4M2")).toBeTruthy();
  });

  it("runs out, by the clock or by the server's word", async () => {
    await open();
    page.http["/api/pair/code"] = code("a", 6);
    await page.click("Show a code");
    await page.pass(12_000);
    expect(about()).toContain("That code has expired.");
    page.http["/api/pair/code"] = code("b", 900);
    page.http["/api/pair/code/b"] = { body: { state: "gone" } };
    await page.click("New code");
    await page.pass(2_000);
    expect(about()).toContain("That code has expired.");
    const asked = () => page.asked.filter((a) => a.path === "/api/pair/code/b").length;
    const before = asked();
    await page.pass(6_000);
    expect(asked()).toBe(before);
  });

  it("says why there's none", async () => {
    await open();
    page.http["/api/pair/code"] = { status: 500, body: "too many codes" };
    await page.click("Show a code");
    expect(about()).toContain("too many codes");
    page.http["/api/pair/code"] = code("a");
    await page.click("New code");
    expect(screen.getByLabelText("Code KQ7-4M2")).toBeTruthy();
  });
});

describe("the web server", () => {
  it.each([
    ["running", "RunningOn http://127.0.0.1:8790"],
    ["starting", "Startingon http://127.0.0.1:8790"],
    ["off", "OffTurn it on"],
    ["service", "Stood aside"],
    ["taken", "Port takenSomething else listens on 127.0.0.1:8790"],
    ["unmanaged", "Not kept here"],
  ])("%s says so", async (run, said) => {
    await open({ web: { run } });
    expect(section("Web server").querySelector(".web-run")!.textContent!.toLowerCase()).toContain(said.toLowerCase());
  });

  it("turns off on a second tap, and on with one", async () => {
    await open();
    await page.click(/Start with Valkyrie/, "switch");
    expect(changed()).toEqual([]);
    expect(page.text()).toContain("This page stops too");
    // Going elsewhere takes it back.
    await page.user.click(field("Port"));
    await page.pass();
    await page.click(/Start with Valkyrie/, "switch");
    says({ web: { on: false, run: "off" } });
    await page.click(/Tap again to turn it off/, "switch");
    expect(changed()).toEqual([{ on: false }]);
    expect(on(/Start with Valkyrie/)).toBe(false);
    await page.click(/Start with Valkyrie/, "switch");
    expect(changed()[1]).toEqual({ on: true });
  });

  it("listens on every interface only on a second tap", async () => {
    await open();
    await page.click(/This machine/, "radio");
    await page.click(/All interfaces/, "radio");
    expect(page.text()).toContain("Anyone who can reach the port");
    says({ web: { listen: "0.0.0.0:8790" } });
    await page.click(/Tap again to listen/, "radio");
    expect(on(/All interfaces/, "radio")).toBe(true);
    await page.click(/This machine/, "radio");
    expect(changed()).toEqual([{ listen: "0.0.0.0:8790" }, { listen: "127.0.0.1:8790" }]);
  });

  it("shows an address set by hand, and keeps it when only the port changes", async () => {
    await open({ web: { listen: "[::1]:9000" } });
    expect(row(/^::1/, "radio").getAttribute("aria-disabled")).toBe("true");
    expect(field("Port").value).toBe("9000");
    await page.fill(field("Port"), "91x2345");
    expect(field("Port").value).toBe("91234");
    await page.press("{Enter}");
    expect(changed()).toEqual([{ listen: "[::1]:91234" }]);
  });

  it("saves the phone's address as you leave the field, and only a new one", async () => {
    await open();
    expect(field("Phone URL").placeholder).toBe("https://me.ts.net");
    await page.user.click(field("Phone URL"));
    await page.press("{Enter}");
    await page.user.click(field("Port"));
    await page.press("{Enter}");
    expect(changed()).toEqual([]);
    await page.fill(field("Phone URL"), "https://x.y");
    // What it's told meanwhile doesn't write over your typing.
    await page.pass(4_000);
    expect(field("Phone URL").value).toBe("https://x.y");
    says({ web: { url: "https://x.y" } });
    await page.user.click(field("Port"));
    await page.pass();
    expect(changed()).toEqual([{ url: "https://x.y" }]);
    expect(field("Phone URL").value).toBe("https://x.y");
  });

  it("doesn't save on the Enter that picks an input method's word (#793)", async () => {
    await open();
    await page.fill(field("Phone URL"), "https://日本");
    pickWord(field("Phone URL"));
    await page.pass();
    expect(changed()).toEqual([]);
    await page.press("{Enter}");
    expect(changed()).toEqual([{ url: "https://日本" }]);
  });

  it("says why a change didn't take", async () => {
    await open();
    says({ web: new Error("agents can't") });
    await page.click(/Let my other machines/, "switch");
    expect(section("Web server").textContent).toContain("agents can't");
  });

  it.each([
    [{ on: false, port: 7900, addrs: [], note: null }, "reach port 7900"],
    [{ on: true, port: 7900, addrs: ["100.1.2.3:7900", "x"], note: null }, "On 100.1.2.3:7900, x, your own machines only"],
    [{ on: true, port: 0, addrs: [], note: "no tailscale" }, "Not listening: no tailscale"],
  ])("says whether your other machines can connect", async (host, said) => {
    await open({ web: { host } });
    expect(section("Web server").textContent).toContain(said);
    await page.click(/Let my other machines/, "switch");
    expect(changed()).toEqual([{ host_listen: !host.on }]);
  });

  it("can't be changed before it's known", async () => {
    await open({ web: new Error("older than this app") });
    expect(within(section("Web server")).getByRole("status").textContent).toBe("Couldn't read its settingsolder than this app");
    says({});
    await page.pass(20_000);
    expect(section("Web server").textContent).not.toContain("Couldn't read");
    closePage();
    await open({ web: new Error("no") });
    expect(row(/Start with Valkyrie/).disabled).toBe(true);
    expect(field("Port").disabled).toBe(true);
  });
});

describe("updates and reviews", () => {
  it.each([
    ["stable", "Downloads each release"],
    ["edge", "Downloads edge"],
    ["source", "Pulls and builds main"],
    [null, "Not on Windows"],
  ])("says what updating a %s install does", async (install, said) => {
    await open({ updates: { install } });
    expect(section("Updates").textContent).toContain(said);
    expect(row(/Automatically update/).disabled).toBe(install === null);
  });

  it("follows what changes elsewhere, and asks nothing while disconnected", async () => {
    await open({ updates: { on: false, status: "waiting" } });
    expect(page.text()).not.toContain("waiting");
    says({ web: { run: "taken" }, updates: { on: true, status: "building" } });
    await page.pass(2_500);
    expect(page.text()).toContain("Port taken");
    expect(page.text()).toContain("building");
    await page.drop(page.home);
    // What was last known stays, not an error for asking nobody.
    expect(page.text()).toContain("Something else listens");
  });

  it("turns updates on, says how they stand, and why not", async () => {
    await open();
    says({ updates: { on: true, status: "up to date" } });
    await page.click(/Automatically update/, "switch");
    expect(changed("follow_main")).toEqual([{ on: true }]);
    expect(within(section("Updates")).getByRole("status").textContent).toBe("up to date");
    says({ updates: new Error("agents can't") });
    await page.click(/Automatically update/, "switch");
    expect(within(section("Updates")).getByRole("status").textContent).toBe("Couldn't change itagents can't");
  });

  it("says when updates and features couldn't be read, not that a change failed", async () => {
    await open({ updates: new Error("too old"), reviews: new Error("too old") });
    for (const name of ["Updates", "Features"]) expect(within(section(name)).getByRole("status").textContent).toBe("Couldn't read ittoo old");
  });

  it("turns the second look at pull requests on and off, or says why not", async () => {
    await open();
    says({ reviews: "on" });
    await page.click(/Review each piece/, "switch");
    expect(on(/Review each piece/)).toBe(true);
    says({ reviews: new Error("busy") });
    await page.click(/Review each piece/, "switch");
    expect(changed("piece_reviews")).toEqual([{ on: true }, { on: false }]);
    expect(section("Features").textContent).toContain("Couldn't change itbusy");
    expect(on(/Review each piece/)).toBe(true);
  });
});

describe("another machine's", () => {
  it("are shown and changed there, and warn before cutting this page off", async () => {
    await open({ box: true, web: { host: { on: true, port: 7900, addrs: ["a"], note: null } } }, "box");
    expect(page.text()).toContain("Keeps the app running on box");
    await page.click(/Start with Valkyrie/, "switch");
    expect(page.text()).toContain("box drops off here until it starts again");
    await page.click(/Let my other machines/, "switch");
    expect(changed("web_server_config", page.box)).toEqual([]);
    await page.click(/Tap again to turn it off/, "switch");
    await page.click(/Automatically update/, "switch");
    expect(changed("web_server_config", page.box)).toEqual([{ host_listen: false }]);
    expect(changed("follow_main", page.box)).toEqual([{ on: true }]);
    expect([changed(), changed("follow_main")]).toEqual([[], []]);
  });

  it("aren't when it's gone, and home's come back with a click", async () => {
    await open({ box: true }, "box");
    // Updates is far from Daemon's picker, so it has its own.
    expect(within(section("Updates")).getByRole<HTMLSelectElement>("combobox", { name: "Host" }).value).toBe("box");
    await page.drop(page.box);
    expect(screen.queryByRole("heading", { name: "Web server" })).toBeNull();
    expect(row(/Automatically update/).disabled).toBe(true);
    expect(section("Updates").textContent).toContain("box isn't connected");
    await page.click("Show home");
    expect(page.text()).toContain("Keeps this app running on this machine");
  });
});

it("has its Connections on a tab of their own", async () => {
  page = await openPage({ box: true });
  await page.pass(5_000);
  const { Settings } = await import("./Settings");
  await page.show(<Settings connections />);
  expect(screen.queryByRole("heading", { name: "Look" })).toBeNull();
  expect(screen.getByRole("heading", { name: "Other hosts" })).toBeTruthy();
});
