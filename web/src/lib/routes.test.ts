import { describe, expect, it } from "vitest";
import { docHash, featureHash, HASH, parseFeatureHash, itemHash, memoryShelf, moved, parseThing, chatHash, parseChatHash, pastChatHash } from "./routes";
import { jobEditHash, jobHash, newJobHash } from "./jobs";
import { HOME } from "./fleet";

describe("moved", () => {
  it("sends the old pages to their section's tab", () => {
    expect(moved("#/decisions")).toBe(HASH.memory);
    expect(moved("#/memory/notes")).toBe(HASH.lessons);
    expect(moved("#/memory/review")).toBe(HASH.checkUp);
    expect(moved("#/docs")).toBe(HASH.docs);
    expect(moved("#/wiki")).toBe(HASH.wiki);
    expect(moved("#/summary")).toBe(HASH.history);
    expect(moved("#/digest")).toBe(HASH.history);
    expect(moved("#/history/summary")).toBe(HASH.history);
    expect(moved("#/search")).toBe(HASH.search);
    expect(moved("#/supervisor")).toBe(HASH.supervisor);
  });

  it("sends Watch, Flow and Features to where they are (#575), a feature's address with its item", () => {
    expect(moved("#/watch")).toBe(HASH.watch);
    expect(moved("#/board")).toBe(HASH.watch);
    expect(moved("#/backlog/flow")).toBe(HASH.flow);
    expect(moved("#/backlog/features")).toBe(HASH.features);
    expect(moved("#/backlog/features/12")).toBe(featureHash(12));
    for (const h of [HASH.flow, HASH.features, HASH.watch, featureHash(12)]) expect(moved(h)).toBeNull();
  });

  it("keeps a doc's key when its link moves", () => {
    expect(moved("#/docs/p1a2b")).toBe("#/memory/docs/p1a2b");
    expect(moved("#/docs/p1a2b")).toBe(docHash("p1a2b"));
  });

  it("sends a build order's old page to the backlog, since build orders are gone (#285)", () => {
    expect(moved("#/backlog/order/%2Fhome%2Fme%2Fvalk")).toBe(HASH.backlog);
    expect(moved("#/backlog/order/")).toBe(HASH.backlog);
  });

  it("leaves pages that haven't moved alone", () => {
    for (const h of ["", "#/", "#/history", "#/backlog", "#/backlog/3", "#/s/4", "#/memory/docs", "#/settings"]) {
      expect(moved(h)).toBeNull();
    }
  });
});

describe("memoryShelf", () => {
  it("reads Memory's shelves, null for the section itself", () => {
    expect(memoryShelf(HASH.memory)).toBeNull();
    expect(memoryShelf("#/memory/decisions")).toBe("decisions");
    expect(memoryShelf(HASH.checkUp)).toBe("check-up");
    expect(memoryShelf(HASH.habits)).toBe("habits");
    expect(memoryShelf("#/memory/notes")).toBeUndefined();
    expect(memoryShelf(HASH.lessons)).toBe("lessons");
    expect(memoryShelf(HASH.docs)).toBeUndefined();
    expect(memoryShelf("#/memory/skills/2")).toBeUndefined();
  });
});

describe("things on a host (#492)", () => {
  it("names another host with @, and home with nothing", () => {
    expect(itemHash(3)).toBe("#/backlog/3");
    expect(itemHash(3, "box")).toBe("#/backlog/3@box");
    expect(itemHash("new", "box")).toBe("#/backlog/new@box");
    expect(docHash("p1a2b", "box")).toBe("#/memory/docs/p1a2b@box");
    expect(jobHash("daily brief", "box")).toBe("#/job/daily%20brief@box");
    expect(jobEditHash("daily", "box")).toBe("#/job/daily@box/edit");
    expect(newJobHash()).toBe("#/jobs/new");
  });

  it("reads back every address it writes", () => {
    for (const host of [HOME, "box", "my-laptop"]) {
      expect(parseThing(itemHash(12, host))).toEqual({ page: "item", id: 12, host });
      expect(parseThing(itemHash("new", host))).toEqual({ page: "item", id: null, host });
      expect(parseThing(itemHash(12, host, true))).toEqual({ page: "item", id: 12, host, edit: true });
      expect(parseThing(docHash("p9f", host))).toEqual({ page: "doc", key: "p9f", host });
      expect(parseThing(jobHash("a@b c", host))).toEqual({ page: "job", name: "a@b c", host });
      expect(parseThing(jobEditHash("daily", host))).toEqual({ page: "job-form", name: "daily", host });
      expect(parseThing(newJobHash(host))).toEqual({ page: "job-form", name: null, host });
    }
  });

  it("isn't fooled by what isn't a host or a thing", () => {
    expect(parseThing("#/backlog/3@Box")).toBeNull();
    expect(parseThing("#/backlog/3@")).toBeNull();
    expect(parseThing("#/backlog")).toBeNull();
    expect(parseThing("#/s/3@box")).toBeNull();
    expect(parseThing("#/job/%E0")).toBeNull();
  });
});

describe("chat addresses (#530)", () => {
  it("name a chat, live or ended, on its host", () => {
    for (const [hash, want] of [
      [chatHash(12), { id: 12, host: "" }],
      [chatHash(12, "box"), { id: 12, host: "box" }],
      [pastChatHash("17-3"), { key: "17-3", host: "" }],
      [pastChatHash("17-3", "box"), { key: "17-3", host: "box" }],
    ] as const)
      expect(parseChatHash(hash)).toEqual(want);
    expect(parseChatHash("#/chat")).toBeNull();
    expect(parseChatHash("#/chat/p/../x@box")).toBeNull();
  });
});

describe("feature addresses (#484)", () => {
  it("name an item, or none for the bare tab", () => {
    expect(parseFeatureHash(featureHash(12))).toBe(12);
    expect(parseFeatureHash(HASH.features)).toBeNull();
    expect(parseFeatureHash("#/work/features/x")).toBeUndefined();
    expect(parseFeatureHash(itemHash(12))).toBeUndefined();
    expect(parseThing(featureHash(12))).toBeNull();
  });
});
