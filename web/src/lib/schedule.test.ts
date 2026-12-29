import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { COMMON, cronWords, nextWords } from "./schedule";

const cases = JSON.parse(readFileSync(new URL("../../../crates/valkyrie-proto/tests/fixtures/schedules.json", import.meta.url), "utf8")) as {
  words: [string, string | null][];
  next: [number, string][];
  common: [string, string][];
};

// The TUI says the same (schedule.rs).
it.each(cases.words)("reads %j as %j", (cron, words) => expect(cronWords(cron)).toBe(words));
it("offers the times the TUI does", () => expect(COMMON.map((c) => [c, cronWords(c)])).toEqual(cases.common));
it.each(cases.next)("says a fire %d ms away is %j", (ms, words) => expect(nextWords(ms)).toBe(words));
