// @vitest-environment happy-dom
// Pairing this device, the desktop app's hosts, and the tutor's button.
import { afterEach, describe, expect, it, vi } from "vitest";
import { closePage, openPage, screen, type Page, type Size } from "../screen.testkit";

let page: Page;
const LINK = "abcdefghij0123456789xyz";
const field = () => screen.getByRole<HTMLInputElement>("textbox");
const sent = () => page.asked.filter((a) => a.path === "/api/pair").map((a) => JSON.parse(a.init!.body as string).code as string);

afterEach(() => {
  closePage();
  vi.unstubAllGlobals();
  delete (window as { __VALK_HOSTS__?: unknown }).__VALK_HOSTS__;
});

describe("pairing", () => {
  const open = async ({ size, hash = "", reply }: { size?: Size; hash?: string; reply?: { status?: number; body?: unknown } } = {}) => {
    page = await openPage({ size });
    page.store.forgetToken();
    if (reply) page.http["/api/pair"] = reply;
    location.hash = hash;
    const { Pair } = await import("./Pair");
    await page.show(<Pair />);
  };

  it("takes a code as typed, or a link", async () => {
    await open({ reply: { body: { token: "new" } } });
    expect(page.text()).toContain("valk web open");
    const pair = () => screen.getByRole<HTMLButtonElement>("button", { name: "Pair" });
    await page.fill(field(), "KQ7");
    expect(pair().disabled).toBe(true);
    await page.fill(field(), "kq7 4m2");
    await page.click("Pair");
    expect(sent()).toEqual(["KQ74M2"]);
    expect(page.state().token).toBe("new");
  });

  it("starts at once from a link, and takes the code out of the address", async () => {
    await open({ hash: `#pair=${LINK}`, reply: { body: { token: "new" } } });
    expect(sent()).toEqual([LINK]);
    expect(page.hash()).toBe("");
    expect(page.state().token).toBe("new");
  });

  it("says why it failed, and takes another code", async () => {
    await open({ hash: `#pair=${LINK}`, reply: { status: 403, body: "That code was used" } });
    expect(page.text()).toContain("That code was used");
    expect(page.state().token).toBeNull();
    page.http["/api/pair"] = { status: 500, body: "" };
    await page.fill(field(), "KQ7-4M2");
    await page.press("{Enter}");
    expect(page.text()).toContain("pairing failed");
    expect(field().value).toBe("");
    // The same code once more is another try.
    await page.fill(field(), "KQ7-4M2");
    await page.press("{Enter}");
    expect(sent()).toHaveLength(3);
    // It failing says enough: not that it isn't paired.
    page.store.useApp.setState({ status: "unpaired" });
    await page.pass();
    expect(page.text()).not.toContain("isn't paired anymore");
  });

  it("takes a development daemon's token without asking", async () => {
    await open();
    await page.fill(field(), "dev-token");
    await page.click("Pair");
    expect(sent()).toEqual([]);
    expect(page.state().token).toBe("dev-token");
  });

  it("has the desktop app pair its own window, asked once", async () => {
    const app = window as { __VALK_DESKTOP__?: boolean };
    app.__VALK_DESKTOP__ = true;
    const to: string[] = [];
    vi.spyOn(location, "href", "set").mockImplementation((v: string) => void to.push(v));
    await open({ hash: `#pair=${LINK}`, reply: { status: 403, body: "used" } });
    expect(to).toEqual(["valk-desktop://pair"]);
    await page.fill(field(), "KQ7-4M2");
    await page.press("{Enter}");
    expect(to).toHaveLength(1);
    delete app.__VALK_DESKTOP__;
  });

  it("tells a phone about the QR code, and one that was paired that it isn't", async () => {
    await open({ size: "phone" });
    expect(page.text()).toContain("scan the QR code");
    expect(page.text()).not.toContain("valk web open");
    page.store.useApp.setState({ status: "unpaired" });
    await page.pass();
    expect(page.text()).toContain("This device isn't paired anymore.");
  });
});

describe("the desktop app's hosts", () => {
  const show = async (said: unknown) => {
    page = await openPage();
    (window as { __VALK_HOSTS__?: unknown }).__VALK_HOSTS__ = said;
    const { HostButton } = await import("./Hosts");
    await page.show(<HostButton />);
  };
  /** Where the page went, for the app to hear. */
  const went = () => {
    const to: string[] = [];
    vi.spyOn(location, "href", "set").mockImplementation((v: string) => void to.push(v));
    return to;
  };

  it("aren't there in a browser", async () => {
    await show(undefined);
    expect(screen.queryByRole("button")).toBeNull();
    (window as { __VALK_HOSTS__?: unknown }).__VALK_HOSTS__ = { current: null, hosts: [] };
    window.dispatchEvent(new Event("valk-hosts"));
    await page.pass();
    expect(screen.getByRole("button", { name: "Host: This computer. Switch host" })).toBeTruthy();
  });

  it("open in windows of their own, by asking the app", async () => {
    await show({ current: "box", hosts: ["box", "me@den"] });
    const to = went();
    const button = () => page.click(/^Host: box/);
    await button();
    expect(screen.getByRole("button", { name: "box" }).getAttribute("aria-current")).toBe("page");
    await page.click("box");
    expect(to).toEqual([]);
    expect(screen.queryByRole("dialog")).toBeNull();
    await button();
    await page.click("me@den");
    await button();
    await page.click("This computer");
    await button();
    await page.fill(field(), "-oProxy");
    expect(field().getAttribute("aria-invalid")).toBe("true");
    await page.press("{Enter}");
    await page.user.click(field());
    screen.getByRole("dialog").querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await page.fill(field(), " new ");
    await page.user.click(screen.getByText("Connect", { selector: "button" }));
    expect(to).toEqual(["valk-desktop://host/me%40den", "valk-desktop://local", "valk-desktop://host/new"]);
  });

  it("close with a click outside, not one that began inside", async () => {
    await show({ current: null, hosts: ["box"] });
    await page.click(/^Host:/);
    const dialog = screen.getByRole("dialog");
    await page.user.pointer([{ keys: "[MouseLeft>]", target: field() }, { keys: "[/MouseLeft]", target: dialog }]);
    await page.pass();
    expect(screen.queryByRole("dialog")).toBeTruthy();
    await page.user.click(dialog);
    await page.pass();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: /^Host:/ }));
  });
});

describe("the tutor's button", () => {
  it("starts it once, and opens it, or says why not", async () => {
    page = await openPage();
    const { TutorButton } = await import("./Tutor");
    await page.show(<TutorButton label="Learn" />);
    page.home.answers.tutor = new Error("no claude");
    await page.click("Learn");
    expect(page.toast()).toBe("Couldn't start the tutor: no claude");
    page.home.answers.tutor = { t: "session", info: { id: 5 } };
    page.home.holding = true;
    await page.click("Learn");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Starting…" }).disabled).toBe(true);
    page.home.release();
    await page.pass();
    expect(page.hash()).toBe("#/s/5");
  });
});
