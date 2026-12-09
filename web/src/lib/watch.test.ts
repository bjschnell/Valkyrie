import { describe, expect, it } from "vitest";
import type { SessionInfo } from "../proto";
import { onWatch } from "./watch";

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
