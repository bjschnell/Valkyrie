import { describe, expect, it } from "vitest";
import cases from "../../../crates/valkyrie-proto/src/intent_cases.json";
import type { Intent } from "../proto";
import { accepts, checksKept, checksOf, editsByPart, formOf, intentChange } from "./intent";

const intent = (more: Partial<Intent> = {}): Intent => ({ by: "claude", boot: 1, at: 1, why: "w", ...more });

describe("an item's checks", () => {
  it.each(cases)("$name", ({ body, checks }) => expect(checksOf({ body })).toEqual(checks));

  it("are the accepted intent's when it has any", () => {
    const body = "Done when:\n- from the body";
    expect(checksOf({ body, intent: intent({ done_when: ["agreed"] }) })).toEqual(["agreed"]);
    expect(checksOf({ body, intent: intent() })).toEqual(["from the body"]);
  });
});

describe("what Accept accepts", () => {
  it("is the item, and its draft only once that's accepted", () => {
    expect(accepts({ status: "proposed", intent_draft: intent() })).toBe("item");
    expect(accepts({ status: "open", intent_draft: intent() })).toBe("intent");
    expect(accepts({ status: "open" })).toBeNull();
    expect(accepts({ status: "shipped", intent_draft: intent() })).toBeNull();
  });
});

describe("the intent form", () => {
  it("sends nothing when nothing changed", () => {
    const from = intent({ done_when: ["one", "two"] });
    expect(intentChange(formOf(from), from, null)).toBeNull();
    expect(intentChange(formOf(null), null, null)).toBeNull();
  });

  it("sends a check per line, bullets off, naming the draft it settles", () => {
    const draft = intent({ done_when: ["one"] });
    const change = intentChange({ ...formOf(draft), done_when: "- one\n\ntwo\nTwo" }, draft, draft);
    expect(change).toMatchObject({ do: "intent", intent: { why: "w", done_when: ["one", "two"] }, draft });
  });
});

describe("a change to an agreed intent (#746)", () => {
  const change = intent({
    done_when: ["it opens in 1s", "it saves", "it exports"],
    edits: [
      { part: "not_doing", now: "sync" },
      { part: "done_when", now: "it exports" },
      { part: "done_when", was: "it opens fast", now: "it opens in 1s" },
      { part: "done_when", was: "it prints" },
    ],
  });

  it("reads by part, in the order an intent does", () => {
    expect(editsByPart(change).map((p) => [p.name, p.edits.length])).toEqual([["Done when", 3], ["Not doing", 1]]);
  });

  it("counts the checks it leaves alone", () => {
    expect(checksKept(change)).toBe("1 other check stays as it is");
    expect(checksKept({ ...change, done_when: [...change.done_when!, "it loads"] })).toBe("2 other checks stay as they are");
    expect(checksKept({ ...change, done_when: ["it exports"] })).toBe("");
  });
});
