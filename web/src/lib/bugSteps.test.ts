import { describe, expect, it } from "vitest";
import type { StepKind, WorkStep } from "../proto";
import { thenRan } from "./bugSteps";

/** A run of `command` at `commit`, `+` after it for uncommitted changes. */
const run = (id: number, kind: StepKind, command: string, exit: number | null, commit: string): WorkStep => ({
  id,
  kind,
  by: "claude",
  at: 0,
  outcome: "done",
  commit: commit.replace("+", ""),
  dirty: commit.endsWith("+"),
  proof: [{ is: "run", command, exit, output: "", ms: 1 }],
});

// The same cases as bug_steps.rs.
describe("the test that failed", () => {
  const failed = run(1, "failing-test", "cargo test tabs", 101, "a");
  it.each([
    [[], "not seen passing yet"],
    [[run(2, "tests", "cargo  test tabs", 0, "b")], "then passed, same command"],
    [[run(2, "failing-test", "cargo test tabs", 0, "b")], "then passed, same command"],
    [[run(2, "tests", "cargo test", 0, "b")], "not seen passing yet"],
    [[run(2, "tests", "cargo test tabs", 127, "b")], "not seen passing yet"],
    [[run(2, "tests", "cargo test tabs", 0, "b"), run(3, "tests", "cargo test tabs", 1, "c")], "then failed again, same command"],
    [[run(2, "tests", "cargo test tabs", 0, "a")], "then passed with no code changed"],
  ])("%#: pairs only with a later run of its command", (later, says) => {
    const got = thenRan([failed, ...later]);
    expect(got?.says).toBe(says);
    expect(got?.state === "passed").toBe(says === "then passed, same command");
  });

  it.each([
    ["a+", "a+"],
    ["a", "a+"],
    ["a+", "a"],
  ])("pairs on one commit when something was uncommitted: %s then %s", (before, after) => {
    expect(thenRan([run(1, "failing-test", "t", 1, before), run(2, "tests", "t", 0, after)])?.state).toBe("passed");
  });

  it("has nothing to pair before a failure, or with a command cut short", () => {
    expect(thenRan([run(1, "tests", "t", 0, "a")])).toBeNull();
    expect(thenRan([run(1, "failing-test", "t…", 1, "a"), run(2, "tests", "t…", 0, "b")])?.step).toBeNull();
    expect(thenRan([run(1, "tests", "t", 0, "a"), run(2, "failing-test", "t", 1, "b")])?.step).toBeNull();
  });
});
