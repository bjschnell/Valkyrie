// @vitest-environment happy-dom
// Settings' Connections tab: this machine's other hosts, adding and pairing
// one, and what the lists elsewhere say of them.
import { afterEach, describe, expect, it, vi } from "vitest";
import { closePage, openPage, screen, within, type Page } from "../screen.testkit";
import type { World } from "../store.testkit";

let page: Page;
const CODE = "KQ7-4M2";
async function open({ box = true, pair, paired = true, hosts, ready }: { box?: boolean; pair?: string; paired?: boolean; hosts?: string[]; ready?: (w: Pick<World, "home" | "box" | "local" | "http">) => void } = {}) {
  page = await openPage({ box, ready: (w) => {
    if (!paired) w.local.removeItem("valk.host.box");
    if (hosts) w.home.answers.hosts = { t: "hosts", hosts };
    ready?.(w);
  } });
  await page.pass(5_000);
  const { Connections } = await import("./Connections");
  location.hash = "#/settings/connections";
  await page.show(<Connections pair={pair} />);
}
const row = (name = /^box/) => screen.getByRole("button", { name });
const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name);
const button = (name: string) => screen.queryByRole<HTMLButtonElement>("button", { name });
const reach = () => row().querySelector(".state-tag")!.textContent;
const kept = () => page.local.getItem("valk.host.box");

afterEach(closePage);

describe("the hosts", () => {
  it("lists each with its reach, version and when it last answered", async () => {
    await open();
    expect(page.text()).toContain("The Valkyrie this page comes from");
    expect(reach()).toBe("connected");
    expect(row().textContent).toContain("Its sessions show on Home");
    expect(row().textContent).toMatch(/seen .* ago/);
    await page.click(/^box/);
    expect(button("Try again")).toBeNull();
    expect(button("Pair with a code")).toBeNull();
    expect(button("Remove")).toBeTruthy();
    await page.click(/^box/);
    expect(button("Remove")).toBeNull();
  });

  it("says how to start with none, or that it's asking", async () => {
    await open({ box: false, hosts: [] });
    expect(page.text()).toContain("None yet.");
    page.store.useApp.setState({ hostList: null });
    await page.pass();
    expect(page.text()).toContain("Asking the home daemon");
  });

  it("says why one isn't connected, and tries again", async () => {
    await open();
    await page.click(/^box/);
    await page.drop(page.box);
    await page.pass(100);
    expect(["connecting", "unreachable"]).toContain(reach());
    const before = page.box.socket;
    await page.click("Try again");
    await page.pass(100);
    expect(page.box.socket).not.toBe(before);
    expect(reach()).toBe("connected");
  });

  it.each([
    ["unpaired", null, "box refused this browser's token: pair again"],
    ["outdated", { daemon: 3, app: 4 }, "box runs protocol 3, this app speaks 4"],
    ["unreachable", null, "The home server can't reach box"],
    ["connecting", null, "Connecting…"],
  ])("%s says so", async (status, mismatch, said) => {
    await open();
    const { hosts } = page.state();
    page.store.useApp.setState({ hosts: { box: { ...hosts.box, status: status as never, mismatch } } });
    await page.pass();
    expect(row().textContent).toContain(said);
    expect(reach()).toBe(status);
  });

  it("removes one, and forgets its token", async () => {
    await open();
    expect(kept()).toBeTruthy();
    page.home.answers.hosts = (m) => ({ t: "hosts", hosts: m.set ?? [] });
    await page.click(/^box/);
    await page.click("Remove");
    expect(page.home.got("hosts").at(-1)).toMatchObject({ set: [] });
    expect(kept()).toBeNull();
    expect(page.text()).toContain("None yet.");
  });

  it("relays its pushes to this phone once asked", async () => {
    await open();
    page.store.useApp.setState({ watching: [] });
    await page.pass();
    expect(row().textContent).toContain("No pushes from it yet");
    await page.click(/^box/);
    page.http["/hosts/box/api/watch"] = { status: 404 };
    page.http["/hosts/box/api/watch"] = { status: 404 };
    const answer = fetch;
    vi.stubGlobal("fetch", async (...a: Parameters<typeof fetch>) => (await new Promise((r) => setTimeout(r, 50)), answer(...a)));
    await page.click("Turn on pushes");
    expect(button("Turning on…")!.disabled).toBe(true);
    await page.pass(100);
    expect(page.text()).toContain("can't relay pushes yet");
    vi.stubGlobal("fetch", answer);
    page.http["/hosts/box/api/watch"] = {};
    page.http["/api/watching"] = { body: { hosts: ["box"] } };
    await page.click("Turn on pushes");
    expect(row().textContent).toContain("Pushes to this phone through home");
    expect(button("Turn on pushes")).toBeNull();
    expect(page.text()).not.toContain("can't relay");
  });

  it("goes by keys", async () => {
    await open({ hosts: ["box:7900", "den"] });
    await page.press("{Enter}");
    expect(button("Remove")).toBeNull();
    await page.press("jjjk{Enter}");
    expect(row().getAttribute("aria-current")).toBe("true");
    expect(row().getAttribute("aria-expanded")).toBe("true");
    await page.press("{Enter}{Enter}{Escape}");
    expect(row().getAttribute("aria-expanded")).toBe("false");
    await page.press("{Escape}");
    expect(row().getAttribute("aria-current")).toBeNull();
    expect(page.hash()).toBe("#/settings/connections");
    await page.press("{Escape}");
    expect(page.hash()).toBe("#/settings");
    await page.press("a");
    expect(document.activeElement).toBe(field("Machine name"));
  });
});

describe("adding one", () => {
  it("takes a name and the code it showed", async () => {
    await open({ box: false, hosts: [] });
    page.home.answers.hosts = (m) => ({ t: "hosts", hosts: m.set ?? [] });
    expect(button("Add")!.disabled).toBe(true);
    await page.fill(field("Machine name"), "Box:7900");
    expect(button("Add")!.disabled).toBe(true);
    await page.fill(field("Code"), CODE);
    page.http["/hosts/box/api/pair"] = { status: 403, body: "wrong code" };
    await page.click("Add");
    expect(page.text()).toContain("wrong code");
    expect(field("Machine name").value).toBe("Box:7900");
    page.http["/hosts/box/api/pair"] = { body: { token: "far" } };
    await page.user.click(field("Code"));
    await page.press("{Enter}");
    await page.pass(100);
    expect(page.home.got("hosts").at(-1)).toMatchObject({ set: ["box:7900"] });
    expect(JSON.parse(page.asked.filter((a) => a.path === "/hosts/box/api/pair").at(-1)!.init!.body as string)).toMatchObject({ code: "KQ74M2" });
    expect(kept()).toBe("far");
    expect([field("Machine name").value, field("Code").value]).toEqual(["", ""]);
    expect(page.text()).not.toContain("wrong code");
    expect(row(/^box/)).toBeTruthy();
  });

  it("won't take what isn't a name or a code", async () => {
    await open({ box: false, hosts: [] });
    await page.fill(field("Machine name"), "not a name");
    await page.fill(field("Code"), CODE);
    await page.press("{Enter}");
    await page.fill(field("Machine name"), "box");
    await page.fill(field("Code"), "KQ7");
    await page.press("{Enter}");
    expect(page.asked.filter((a) => a.path.includes("/pair"))).toEqual([]);
  });
});

describe("one listed but not paired", () => {
  it("has its name filled in, the code left to type", async () => {
    await open({ paired: false });
    expect(row().textContent).toContain("Not paired from this browser yet");
    await page.click(/^box/);
    await page.click("Pair with a code");
    expect(field("Machine name").value).toBe("box:7900");
    expect(document.activeElement).toBe(field("Code"));
  });

  it("is filled in again after a pairing that worked", async () => {
    await open({ paired: false });
    page.http["/hosts/box/api/pair"] = { body: { token: "far" } };
    await page.click(/^box/);
    await page.click("Pair with a code");
    await page.press(`${CODE}{Enter}`);
    await page.pass(100);
    expect(field("Machine name").value).toBe("");
    page.store.useApp.setState({ hosts: { box: { ...page.state().hosts.box, status: "unpaired" } } });
    await page.pass();
    await page.click("Pair with a code");
    expect(field("Machine name").value).toBe("box:7900");
  });

  it("has it from the start when you came to pair it, but not once it's paired", async () => {
    await open({ paired: false, pair: "box" });
    expect(field("Machine name").value).toBe("box:7900");
    closePage();
    await open({ pair: "box" });
    expect(field("Machine name").value).toBe("");
    closePage();
    await open({ pair: "gone" });
    expect(field("Machine name").value).toBe("");
  });

  it("has a row in the lists it's missing from, that opens its pairing", async () => {
    await open({ paired: false });
    const { PairRow } = await import("./Connections");
    await page.turn(<PairRow host="box" picked />);
    await page.click(/box: not paired/);
    expect(page.hash()).toBe("#/settings/connections@box");
  });
});

it("tags sessions with their machine only when there's another", async () => {
  await open();
  const { HostTag } = await import("./Connections");
  await page.turn(<><HostTag host="" /> <HostTag host="box" /></>);
  expect(page.text()).toBe("home box");
  closePage();
  await open({ box: false });
  const alone = await import("./Connections");
  await page.turn(<alone.HostTag host="" />);
  expect(page.text()).toBe("");
});

describe("the host picker", () => {
  const show = async (paired = true) => {
    await open({ paired });
    const { HostPicker, HostGate, usePicked } = await import("./HostPicker");
    function Both() {
      const host = usePicked();
      return <><HostPicker /><HostGate host={host}>{`the page for ${host || "home"}`}</HostGate></>;
    }
    await page.turn(<Both />);
    return screen.getByRole<HTMLSelectElement>("combobox", { name: "Host" });
  };

  it("shows the machine picked", async () => {
    const pick = await show();
    expect(within(pick).getAllByRole("option")).toHaveLength(2);
    await page.user.selectOptions(pick, "box");
    await page.pass();
    expect(page.text()).toContain("on box ▾");
    expect(page.text()).toContain("the page for box");
  });

  it("opens the pairing of one that isn't", async () => {
    const pick = await show(false);
    await page.user.selectOptions(pick, "box");
    await page.pass();
    expect(page.hash()).toBe("#/settings/connections@box");
    expect(page.text()).toContain("the page for home");
  });

  it("can't leave a form for the pairing, and the page says it's connecting", async () => {
    await open({ paired: false });
    const { HostPicker, HostGate } = await import("./HostPicker");
    await page.turn(<><HostPicker pair={false} /><HostGate host="box">page</HostGate></>);
    expect(screen.getByRole<HTMLOptionElement>("option", { name: /^box/ }).disabled).toBe(true);
    expect(page.text()).toContain("box isn't connected");
    page.store.useApp.setState({ hosts: { box: { ...page.state().hosts.box, paired: true, status: "connecting" } } });
    await page.pass();
    expect(page.text()).toContain("Connecting to box");
  });

  it("isn't there with nothing to pick from", async () => {
    await open({ box: false });
    const { HostPicker } = await import("./HostPicker");
    await page.turn(<HostPicker />);
    expect(screen.queryByRole("combobox")).toBeNull();
  });
});
