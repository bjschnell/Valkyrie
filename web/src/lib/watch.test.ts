import { describe, expect, it } from "vitest";
import type { SessionInfo } from "../proto";
import { onWatch, watchedAll, watchFull, watchSplit } from "./watch";
import { sessionKey } from "./fleet";

const s = (id: number, board?: number) => ({ id, board }) as SessionInfo;

describe("onWatch", () => {
  it("is the sessions you watch, in the order they went on", () => {
    const sessions = [s(1, 30), s(2), s(3, 10), s(4, 20), s(5, 10)];
    expect(onWatch(sessions).map((x) => x.id)).toEqual([3, 5, 4, 1]);
  });
  it("is empty with nothing on it", () => {
    expect(onWatch([s(1), s(2)])).toEqual([]);
  });
});

const w = (id: number, board: number | undefined) => ({ id, board }) as SessionInfo;

describe("watchedAll", () => {
  it("merges every host's board by when each went on", () => {
    const all = watchedAll([w(1, 30), w(2, undefined)], [{ name: "box", sessions: [w(1, 10), w(7, 40)] }]);
    expect(all.map((x) => sessionKey(x.s.id, x.host))).toEqual(["1@box", "1", "7@box"]);
  });
  it("shows four as tiles and lists the rest", () => {
    const home = [1, 2, 3].map((id) => w(id, id));
    const far = [{ name: "box", sessions: [4, 5].map((id) => w(id, id)) }];
    const { tiles, more } = watchSplit(watchedAll(home, far));
    expect(tiles.map((x) => x.s.id)).toEqual([1, 2, 3, 4]);
    expect(more.map((x) => sessionKey(x.s.id, x.host))).toEqual(["5@box"]);
  });
});

describe("watchFull", () => {
  it("refuses a fifth across hosts", () => {
    expect(watchFull(3)).toBeNull();
    expect(watchFull(4)).toMatch(/holds 4/);
  });
});
