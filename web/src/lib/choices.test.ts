import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { allowRows, choiceKeys, choiceTone, findChoices, plainYes, promptContext, promptQuestion } from "./choices";
import type { QueueItem } from "../proto";

// Real screens recorded from Claude Code and Codex (crates/valkyrie-agents).
const fixture = (name: string) =>
  readFileSync(new URL(`../../../crates/valkyrie-agents/tests/fixtures/${name}`, import.meta.url), "utf8")
    .split("\n");

describe("findChoices", () => {
  it("reads Claude's permission dialog, wrapped options included", () => {
    const choices = findChoices(fixture("claude_permission_bash.txt"));
    expect(choices.map((c) => c.n)).toEqual([1, 2, 3, 4]);
    expect(choices[0]).toMatchObject({ label: "Yes", selected: true });
    expect(choices[1].label).toBe("Yes, and always allow access to /home/user/project from this project");
    expect(choices[3]).toMatchObject({ label: "No", selected: false });
  });

  it("reads Codex's approval, without the key hints", () => {
    const choices = findChoices(fixture("codex_approval.txt"));
    expect(choices.map((c) => c.label)).toEqual([
      "Yes, proceed",
      "Yes, and don't ask again for commands that start with `touch b.txt`",
      "No, and tell Codex what to do differently",
    ]);
    expect(choices[0].selected).toBe(true);
  });

  it("reads Claude's unnumbered trust check as cursor moves", () => {
    const choices = findChoices(fixture("claude_trust.txt"));
    expect(choices).toEqual([
      { label: "No, exit", selected: true, moves: 0 },
      { label: "Yes, I trust this folder", selected: false, moves: 1 },
    ]);
  });

  it("finds nothing on an idle or working screen", () => {
    expect(findChoices(fixture("claude_idle_live.txt"))).toEqual([]);
    expect(findChoices(fixture("claude_busy_live.txt"))).toEqual([]);
    expect(findChoices(fixture("codex_idle.txt"))).toEqual([]);
  });

  it("ignores a sent message Claude echoes above its input box, wrapped", () => {
    const rule = "─".repeat(80);
    const echoed = [
      "❯ Oh I should say the glitching logo should definitely be in netrunner and the digital rain is cool so let's keep it.",
      "  But on the actual session panels that's where I want to refine the UI and ux for the HUD mode",
      "",
      "✽ Drizzling… (8s · ↓ 140 tokens)",
      "",
    ];
    expect(findChoices([...echoed, rule, "❯", rule, "  ? for shortcuts"])).toEqual([]);
    // Typed into the input box itself and wrapped there.
    expect(findChoices([rule, "❯ a long message typed in the terminal that", "  wraps onto a second line", rule])).toEqual(
      [],
    );
  });

  it("ignores a numbered list with no cursor on it", () => {
    expect(findChoices(["Plan:", "1. build", "2. test", "3. ship", "$ "])).toEqual([]);
  });

  it("ignores a numbered list in ordinary output far above", () => {
    const lines = ["Steps:", "1. build", "2. test", ...Array(40).fill("log line"), "$ "];
    expect(findChoices(lines)).toEqual([]);
  });
});

describe("Claude's multi-select question", () => {
  // Recorded from Claude Code 2.1.325, Banana ticked. A number or Enter only ticks
  // a box; the answers go in from the Submit tab, one Right away.
  const screen = fixture("claude_multiselect.txt");

  it("offers a Submit after the options, which presses Right", () => {
    const choices = findChoices(screen);
    expect(choices.map((c) => c.label)).toEqual([
      "[ ] Apple Crisp, sweet, and the classic pick.",
      "[✔] Banana Soft, potassium-heavy, easy to carry.",
      "[ ] Cherry Small, tart or sweet, and a bit of a pain to pit.",
      "[ ] Type something",
      "Chat about this",
      "Submit",
    ]);
    const submit = choices[choices.length - 1];
    expect(choiceKeys(choices, submit)).toEqual(["right"]);
  });

  it("ticks an option by moving to it and pressing Enter, as before", () => {
    const choices = findChoices(screen);
    expect(choiceKeys(choices, choices[2])).toEqual(["down", "down", "enter"]);
  });

  it("reads the Submit tab's review as a plain prompt", () => {
    const choices = findChoices(fixture("claude_multiselect_review.txt"));
    expect(choices.map((c) => c.label)).toEqual(["Submit answers", "Cancel"]);
    expect(choiceKeys(choices, choices[0])).toEqual(["enter"]);
  });

  it("adds no Submit to a single-select question", () => {
    const choices = findChoices(fixture("claude_question.txt"));
    expect(choices.map((c) => c.label)).not.toContain("Submit");
  });
});

describe("choiceTone (#712)", () => {
  it("is green for a permission's first option, whatever it's called", () => {
    expect(choiceTone("Yes", 0, "permission")).toBe("yes");
    expect(choiceTone("Run it once", 0, "permission")).toBe("yes");
    expect(choiceTone("Yes, and don't ask again", 1, "permission")).toBe("");
  });

  it("leaves a question's answers plain", () => {
    expect(choiceTone("10 minutes (Recommended)", 0, "question")).toBe("");
    expect(choiceTone("Yes, push it", 0, "question")).toBe("");
  });

  it("goes by the words on a prompt read off the screen", () => {
    expect(choiceTone("Yes, I trust this folder", 0, "screen")).toBe("yes");
    expect(choiceTone("Always allow", 0, null)).toBe("yes");
    expect(choiceTone("gpt-5.5", 0, "screen")).toBe("");
  });

  it("is red for a refusal", () => {
    expect(choiceTone("No, and tell Claude what to do differently", 2, "permission")).toBe("no");
    expect(choiceTone("Deny", 0, null)).toBe("no");
  });
});

describe("plainYes", () => {
  const c = (...labels: string[]) => labels.map((label, i) => ({ label, selected: i === 0, n: i + 1 }));
  it("picks a first choice that is a plain yes", () => {
    expect(plainYes(c("Yes", "Yes, and don't ask again", "No"))?.label).toBe("Yes");
    expect(plainYes(c("Yes, proceed", "No, and tell Codex what to do differently"))?.label).toBe("Yes, proceed");
  });
  it("never picks a broader grant or a refusal", () => {
    expect(plainYes(c("Yes, allow all edits during this session", "No"))).toBeNull();
    expect(plainYes(c("Always allow", "No"))).toBeNull();
    expect(plainYes(c("No", "Yes"))).toBeNull();
    expect(plainYes([])).toBeNull();
  });
});

describe("promptContext", () => {
  it("says what Claude's permission prompt is about", () => {
    expect(promptContext(fixture("claude_permission_bash.txt"))).toBe("touch acc.txt — Create empty acc.txt file");
  });
  it("says what Codex's approval is about", () => {
    expect(promptContext(fixture("codex_approval.txt"))).toBe("touch b.txt");
  });
  it("is nothing without a prompt", () => {
    expect(promptContext(["$ ls", "a b c"])).toBeNull();
  });
});

describe("promptQuestion (#585)", () => {
  it("reads a Claude question, under its chip or its tabs", () => {
    expect(promptQuestion(fixture("claude_question.txt"))).toBe("How should the release branch go out?");
    expect(promptQuestion(fixture("claude_question_tabs.txt"))).toBe(
      "The installer and macOS port are ready. Your work laptop installs by cloning from GitHub, so should I commit and push to origin (github.com/bjschnell/Valkyrie)?",
    );
    expect(promptQuestion(fixture("claude_multiselect.txt"))).toBe("Which fruits?");
  });
  it("keeps a long one whole: wrapped rows joined, paragraphs apart", () => {
    const long = Array.from({ length: 30 }, (_, i) => `row ${i} of the question`);
    const lines = ["─".repeat(80), " ☐ Plan", "", ...long, "", "Which one?", "", "❯ 1. A", "  2. B", "─".repeat(80)];
    expect(promptQuestion(lines)).toBe(`${long.join(" ")}\n\nWhich one?`);
  });
  it("shows the answers the Submit tab asks you to review", () => {
    expect(promptQuestion(fixture("claude_multiselect_review.txt"))).toBe(
      "Review your answers\n\n● Which fruits?\n→ Banana, Apple\n\nReady to submit your answers?",
    );
  });
  it("names what a permission is for", () => {
    expect(promptQuestion(fixture("claude_permission_bash.txt"))).toBe(
      "touch acc.txt\nCreate empty acc.txt file\n\nDo you want to proceed?",
    );
    expect(promptQuestion(fixture("codex_approval.txt"))).toBe("$ touch b.txt");
    expect(promptQuestion(fixture("copilot_approval.txt"))).toBe("Do you want to update /run/user/1000/v442/repo/calc.py?");
  });
  it("never drops the start of a command", () => {
    expect(promptQuestion(fixture("copilot_approval_bash.txt"))).toBe(
      "python3 - <<'PY'\nfrom calc import add\nassert add(2, 3) == 5\nprint('ok')\nPY\n\nDo you want to run this command?",
    );
  });
  it("reads above an unnumbered picker wherever its cursor is", () => {
    expect(promptQuestion(["Pick a color", "", "  Red", "❯ Blue"])).toBe("Pick a color");
  });
  it("is nothing without a prompt", () => {
    expect(promptQuestion(["$ ls", "a b c"])).toBeNull();
  });
});

// Copilot echoes each message you sent as `❯ <text>   HH:MM`, wrapped lines
// aligned under it (backlog #472): that's not a menu.
describe("Copilot's screens", () => {
  const edge = (s: string) => `${s.padEnd(79)}┃`;
  it("offer no choice for a sent message, wrapped or not", () => {
    const sent = [
      edge(" ▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄"),
      edge("  ❯ Read calc.py, fix add so it returns the sum, then run `python3 -c   12:49"),
      edge("    \"from calc import add; print(add(2,3))\"`. Reply in one line."),
      edge(" ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀"),
      edge(" ● Ran 1 command, edited 1 file"),
      edge(""),
      edge(" Fixed add; output: 5"),
      " /run/user/1000/v469/repo [⎇ master*%]                   Session: 0.29 AIC used",
      "╻▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄",
      "┃",
      "╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀",
      " Interactive · Manual Approval · / commands   Copilot Fusion → mai-code-2-flash",
    ];
    expect(findChoices(sent)).toEqual([]);
    for (const name of ["copilot_idle.txt", "copilot_busy.txt", "copilot_interrupted.txt", "copilot_resumed.txt"]) {
      expect(findChoices(fixture(name))).toEqual([]);
    }
  });
  it("still offer an approval's numbered options", () => {
    const choices = findChoices(fixture("copilot_approval.txt"));
    expect(choices.map((c) => c.label)).toEqual([
      "Yes",
      "Yes, and don't ask again for file operations when in this repo (/run/user/1000/v442/repo)",
      "No, and tell Copilot what to do differently (Esc to stop)",
    ]);
    expect(choices[0].selected).toBe(true);
    expect(findChoices(fixture("copilot_approval_bash.txt")).map((c) => c.n)).toEqual([1, 2, 3]);
  });
});

describe("allowRows", () => {
  const q = (session: number, state = "needs_input") =>
    ({ session, name: `s${session}`, status: { state, summary: "Bash(ls)" } }) as unknown as QueueItem;
  const yes = { choices: [{ n: 1, label: "Yes" }, { n: 2, label: "No" }], context: null } as Parameters<typeof allowRows>[1][string];

  it("reads every host's queue by sessionKey and keeps each row's host", () => {
    const rows = allowRows(
      [
        { host: "", queue: [q(1), q(2, "working")] },
        { host: "box", queue: [q(1), q(3)] },
      ],
      { "1": yes, "1@box": yes },
    );
    expect(rows.map((r) => [r.key, r.host])).toEqual([
      ["1", ""],
      ["1@box", "box"],
    ]);
  });
  it("leaves out a prompt with no plain yes", () => {
    const ask = { choices: [{ n: 1, label: "Yes, and don't ask again" }], context: null } as Parameters<typeof allowRows>[1][string];
    expect(allowRows([{ host: "box", queue: [q(4)] }], { "4@box": ask })).toEqual([]);
  });
});
