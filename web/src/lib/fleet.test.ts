import { describe, expect, it } from "vitest";
import {
  CLOSE,
  closeStatus,
  HOME,
  ALL,
  hostChoices,
  hostName,
  merged,
  outdatedLine,
  parseSessionHash,
  reach,
  seenLine,
  sessionHash,
  sessionKey,
  unpairedHosts,
  validEntry,
} from "./fleet";
import { pairHash, parsePairHash } from "./routes";

describe("closeStatus", () => {
  it("reads the host proxy's close codes", () => {
    expect(closeStatus(CLOSE.unreachable)).toEqual({ status: "unreachable", retry: true });
    expect(closeStatus(CLOSE.notListed)).toEqual({ status: "unreachable", retry: false });
    expect(closeStatus(CLOSE.notYours)).toEqual({ status: "unreachable", retry: false });
    expect(closeStatus(CLOSE.farUnpaired)).toEqual({ status: "unpaired", retry: false });
  });
  it("leaves any other code to the usual reconnect", () => {
    expect(closeStatus(1006)).toBeNull();
    expect(closeStatus(4000)).toBeNull();
  });
});

describe("reach", () => {
  it("names a row's state as the connections screen does", () => {
    expect(reach("open", true)).toBe("connected");
    expect(reach("reconnecting", true)).toBe("connecting");
    expect(reach(null, true)).toBe("connecting");
    expect(reach("unreachable", true)).toBe("unreachable");
    expect(reach("outdated", true)).toBe("outdated");
    expect(reach("unpaired", true)).toBe("unpaired");
  });
  it("calls a host with no token here unpaired", () => {
    expect(reach("open", false)).toBe("unpaired");
  });
});

describe("session routes", () => {
  it("keeps home's form and tags another host's", () => {
    expect(sessionHash(12)).toBe("#/s/12");
    expect(sessionHash(12, "box")).toBe("#/s/12@box");
    expect(sessionHash(12, "box", true)).toBe("#/s/12@box/review");
  });
  it("reads both back", () => {
    expect(parseSessionHash("#/s/12")).toEqual({ id: 12, host: HOME, review: false });
    expect(parseSessionHash("#/s/12@box/review")).toEqual({ id: 12, host: "box", review: true });
    expect(parseSessionHash("#/s/12@Box.lan")).toBeNull();
    expect(parseSessionHash("#/backlog")).toBeNull();
  });
  it("keys a session by its host, home's by its id alone", () => {
    expect(sessionKey(3)).toBe("3");
    expect(sessionKey(3, "box")).toBe("3@box");
  });
});

describe("merged", () => {
  it("tags rows by host and leaves out hosts that aren't connected", () => {
    const rows = merged(["a"], [
      { name: "box", reach: "connected", rows: ["b"] },
      { name: "old", reach: "outdated", rows: ["c"] },
      { name: "far", reach: "unreachable", rows: ["d"] },
    ]);
    expect(rows).toEqual([
      { row: "a", host: HOME },
      { row: "b", host: "box" },
    ]);
  });
});

describe("rows", () => {
  it("says what an outdated host needs, as a row", () => {
    expect(outdatedLine("box", { daemon: 71, app: 73 })).toBe(
      "box runs protocol 71, this app speaks 73: upgrade one of them",
    );
    expect(outdatedLine("box", null)).toContain("upgrade one of them");
  });
  it("says when a host was last seen", () => {
    expect(seenLine(null, 0)).toBe("never");
    expect(seenLine(0, 5 * 60_000)).toBe("5m ago");
  });
  it("takes a machine name with an optional port", () => {
    expect(validEntry("box")).toBe(true);
    expect(validEntry("laptop:7900")).toBe(true);
    expect(validEntry("box:0")).toBe(false);
    expect(validEntry("evil.example.com")).toBe(false);
    expect(hostName("laptop:7900")).toBe("laptop");
  });
});

describe("unpairedHosts (#554)", () => {
  it("names the hosts this browser never paired or whose token was refused, not ones that are only down", () => {
    expect(
      unpairedHosts({
        huginn: { paired: false, status: null },
        box: { paired: true, status: "unpaired" },
        laptop: { paired: true, status: "unreachable" },
        nas: { paired: true, status: "open" },
        old: { paired: true, status: null },
      }),
    ).toEqual(["huginn", "box"]);
  });

  it("opens Connections on that host", () => {
    expect(pairHash("huginn")).toBe("#/settings/connections@huginn");
    expect(parsePairHash(pairHash("huginn"))).toBe("huginn");
    expect(parsePairHash("#/settings/connections")).toBeNull();
  });
});

describe("hostChoices", () => {
  const hosts = {
    box: { paired: true, status: "open" as const },
    laptop: { paired: true, status: "unreachable" as const },
    nas: { paired: false, status: null },
  };

  it("lists home, then every host; one not connected says why and can't be picked, but an unpaired one leads to pairing (#554)", () => {
    expect(hostChoices(hosts, HOME)).toEqual([
      { host: HOME, label: "home", disabled: false },
      { host: "box", label: "box", disabled: false },
      { host: "laptop", label: "laptop (unreachable)", disabled: true },
      { host: "nas", label: "nas (not paired on this device)", disabled: false, pair: true },
    ]);
  });

  it("keeps the picked host choosable after it drops, so the screen can say so", () => {
    expect(hostChoices(hosts, "laptop").find((c) => c.host === "laptop")).toEqual({ host: "laptop", label: "laptop (unreachable)", disabled: false });
  });

  it("leads with all hosts on Jobs (#521)", () => {
    expect(hostChoices(hosts, ALL, true).map((c) => c.host)).toEqual([ALL, HOME, "box", "laptop", "nas"]);
    expect(hostChoices(hosts, HOME).some((c) => c.host === ALL)).toBe(false);
  });
});
