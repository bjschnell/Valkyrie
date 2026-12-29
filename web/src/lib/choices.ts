// The choices a prompt on screen offers (Claude Code's permission dialog and trust
// check, Codex's approvals, most TUIs' pickers), so the phone can show buttons.
// Numbered options are answered with their number, which both agents take;
// unnumbered ones by moving the program's cursor (`❯`) there and pressing Enter.
// In Claude's multi-select question both only tick a box; its answers go in from a
// Submit tab, so that prompt gets a Submit choice that presses Right to reach it.

import type { Key } from "./keys";
import type { AskKind, QueueItem } from "../proto";
import { sessionKey } from "./fleet";

export interface Choice {
  label: string;
  /** The program's cursor is on it. */
  selected: boolean;
  /** Its number, when the prompt numbers its options. */
  n?: number;
  /** Arrow presses from the cursor to it (negative is up), for unnumbered ones. */
  moves?: number;
  /** Keys that do it, for a step that isn't an option (multi-select's Submit). */
  keys?: Key[];
}

const CURSOR = "[❯›>▶→]";
const NUMBERED = new RegExp(`^(\\s*)(${CURSOR})?\\s*(\\d)[.)]\\s+(.+?)\\s*$`, "u");
const POINTED = new RegExp(`^(\\s*)${CURSOR}\\s+(\\S.*?)\\s*$`, "u");
const CURSOR_LINE = new RegExp(`^\\s*${CURSOR}(\\s|$)`, "u");
const RULE = /^\s*[─━═]{8,}\s*$/u;
/** A message you sent, as Copilot echoes it: `❯ <text>   20:23` (backlog #472). */
const SENT_AT = /\s{2,}\d{1,2}:\d{2}\s*[│┃║]?\s*$/u;
/** A box's left edge: Copilot draws its dialogs in one, `│ ❯ 1. Yes`. */
const LEFT_EDGE = /^[│┃║]/u;
/** A multi-select option's box, ticked or not: `[ ] Apple`, `[✔] Banana`. */
const CHECKBOX = /^\[[ ✔✓xX×]\]\s/u;

/**
 * The prompt in the screen's bottom lines: at least two choices, one under the
 * program's cursor. Without a cursor it's a numbered list in some output, not a
 * question.
 */
export function findChoices(lines: string[], lookback = 25): Choice[] {
  // A box's left edge reads as a space, so its options start a line as anyone's do.
  const tail = lines.slice(Math.max(0, lines.length - lookback)).map((l) => l.replace(LEFT_EDGE, " "));
  const numbered = findNumbered(tail);
  const found = numbered.length >= 2 ? numbered : findPointed(tail);
  if (!found.some((c) => c.selected)) return [];
  // Claude's multi-select: the Submit tab, one Right from its only question (or
  // the next question, then Submit). Its review there is an ordinary prompt.
  if (found.some((c) => CHECKBOX.test(c.label))) {
    return [...found, { label: "Submit", selected: false, keys: ["right"] }];
  }
  return found;
}

/**
 * The keys that pick a choice: its own, or arrows from the program's cursor to it
 * and Enter. Null when there's no cursor to move, and its number picks it.
 */
export function choiceKeys(choices: Choice[], choice: Choice): Key[] | null {
  if (choice.keys) return choice.keys;
  const from = choices.findIndex((c) => c.selected);
  const to = choices.indexOf(choice);
  const moves = choice.moves ?? (from >= 0 ? to - from : null);
  if (moves === null) return null;
  return [...Array<Key>(Math.abs(moves)).fill(moves < 0 ? "up" : "down"), "enter"];
}

/**
 * The last run of options numbered 1, 2, 3…. Indented lines between two options
 * continue the label above them (a wrapped option); a blank line or two may sit
 * between options, more ends the run.
 */
function findNumbered(lines: string[]): Choice[] {
  let best: Choice[] = [];
  let run: Choice[] = [];
  let gap = 0;
  const close = () => {
    if (run.length >= 2) best = run;
    run = [];
    gap = 0;
  };
  for (const line of lines) {
    const m = NUMBERED.exec(line);
    if (m) {
      const n = Number(m[3]);
      if (n !== run.length + 1) close();
      if (n === run.length + 1) {
        run.push({ n, label: clean(m[4]), selected: Boolean(m[2]) });
        gap = 0;
      }
      continue;
    }
    if (!run.length) continue;
    const text = line.trim();
    // Multi-select's Submit row under its options is a step, not a wrapped label.
    const submitRow = text === "Submit" && run.some((c) => CHECKBOX.test(c.label));
    if (text && !submitRow && gap === 0 && /^\s{3,}/.test(line)) {
      // A wrapped label goes on under its option.
      const last = run[run.length - 1];
      last.label = clean(`${last.label} ${text}`);
    } else if (++gap > 2) {
      close();
    }
  }
  close();
  return best;
}

/**
 * Unnumbered options: the cursor's line and its neighbors aligned with it. Only
 * the bottom cursor counts: above an agent's input prompt (`❯` in Claude, `›` in
 * Codex) sit the messages you sent, echoed the same way, wrapped lines aligned.
 */
function findPointed(lines: string[]): Choice[] {
  for (let i = lines.length - 1; i >= 0; i--) {
    if (!CURSOR_LINE.test(lines[i])) continue;
    const m = POINTED.exec(lines[i]);
    // Copilot's echo of a message you sent, its wrapped lines aligned under it.
    if (!m || SENT_AT.test(lines[i])) return [];
    // The option text starts at the same column on every line.
    const column = lines[i].indexOf(m[2]);
    const option = (j: number) => {
      const line = lines[j];
      if (line === undefined || line.trim() === "") return null;
      const lead = line.length - line.trimStart().length;
      return lead === column ? line.trim() : null;
    };
    const above: string[] = [];
    for (let j = i - 1; option(j); j--) above.unshift(option(j)!);
    const below: string[] = [];
    for (let j = i + 1; option(j); j++) below.push(option(j)!);
    const labels = [...above, m[2], ...below];
    // Text typed into Claude's input box, wrapped, with the box's border under it.
    if (labels.length < 2 || RULE.test(lines[i + below.length + 1] ?? "")) return [];
    return labels.map((label, k) => ({
      label: clean(label),
      selected: k === above.length,
      moves: k - above.length,
    }));
  }
  return [];
}

/** Box-drawing borders and key hints (`(esc)`, `(y)`) are not part of the label. */
function clean(label: string): string {
  return label
    .replace(/[│┃║]+\s*$/u, "")
    .replace(/\s+\((?:esc|y|n|a|p|shift\+tab|tab)\)$/iu, "")
    .replace(/\s{2,}/g, " ")
    .trim();
}

/** A refusal is styled as one. */
export function isNegative(label: string): boolean {
  return /^(no\b|deny|reject|cancel|abort|don'?t)/i.test(label);
}

/**
 * What a choice's color says (#712): a refusal is red, and the first option of a
 * request for permission is green. A question's first option is only an answer, so
 * it stays plain; so does one on a prompt read off the screen, unless it says yes.
 */
export function choiceTone(label: string, at: number, ask: AskKind | null | undefined): "yes" | "no" | "" {
  if (isNegative(label)) return "no";
  if (at !== 0 || ask === "question") return "";
  return ask === "permission" || /^(yes|(always )?allow|approve|proceed)\b/i.test(label) ? "yes" : "";
}

/**
 * The prompt's plain yes, if its first choice is one: what "allow all" picks. Never
 * a broader grant ("Yes, and don't ask again", "always"), which stays a choice you
 * make on the prompt itself.
 */
export function plainYes(choices: Choice[]): Choice | null {
  const first = choices[0];
  if (!first) return null;
  const yes = /^(yes|allow|approve|proceed)\b/i.test(first.label);
  const broader = /(always|don'?t ask|for this session|all\b|every)/i.test(first.label);
  return yes && !broader ? first : null;
}

const GENERIC = /^(do you want|would you like|press enter|select an option|esc to|enter to|tip:)/i;
const BORDER = /^[\s│┃║╭╮╰╯─━═┌┐└┘]+|[\s│┃║╭╮╰╯─━═┌┐└┘]+$/gu;

/** The row of a prompt's first option: its 1, or the top of an unnumbered picker. -1 without one. */
function firstOption(lines: string[]): number {
  let pointed = -1;
  for (let i = lines.length - 1; i >= 0; i--) {
    if (NUMBERED.exec(lines[i])?.[3] === "1") return i;
    if (pointed < 0 && POINTED.test(lines[i])) pointed = i;
  }
  if (pointed < 0) return -1;
  // The cursor may be further down: its options start at the same column.
  const column = lines[pointed].indexOf(POINTED.exec(lines[pointed])![2]);
  while (pointed > 0 && lines[pointed - 1].trim() && lines[pointed - 1].search(/\S/) === column) pointed--;
  return pointed;
}

/** The chip or tab bar over a Claude question: ` ☐ Ship it`, `←  ☒ Fruit  ✔ Submit  →`. */
const QUESTION_HEAD = /^\s*[☐☒←✔]\s/u;
/** Asks about the command over it, which has to show with it. */
const BARE_ASK = /^do you want to (proceed|run this command)\b/i;
/** A row that starts its own line, not the wrap of the one above. */
const OWN_LINE = /^([●•→*-]|\d+[.)])\s/u;

/**
 * What the choices on screen answer, in full, to show above their buttons (#585):
 * a Claude question whole, however many rows or paragraphs it takes; for any other
 * prompt the paragraph over its options, with the command above that when it only
 * asks whether to run it. Read off the screen the choices are read off, so the two
 * always match.
 */
export function promptQuestion(screen: string[], lookback = 25): string | null {
  const lines = screen.map((l) => l.replace(LEFT_EDGE, " "));
  const from = Math.max(0, lines.length - lookback);
  const at = firstOption(lines.slice(from));
  if (at < 0) return null;
  const text = (i: number) => lines[i].replace(BORDER, "").trim();
  /** The rows [start, end) of the paragraph that ends above `below`. */
  const above = (below: number): [number, number] => {
    let end = below;
    while (end > 0 && !text(end - 1)) end--;
    let start = end;
    while (start > 0 && text(start - 1)) start--;
    return [start, end];
  };
  const rows = ([start, end]: [number, number]) => Array.from({ length: end - start }, (_, i) => text(start + i));

  const first = from + at;
  let head = first - 1;
  while (head >= 0 && !RULE.test(lines[head]) && !QUESTION_HEAD.test(lines[head])) head--;
  if (head >= 0 && QUESTION_HEAD.test(lines[head])) return unwrap(rows([head + 1, first])) || null;

  const ask = above(first);
  const asked = unwrap(rows(ask));
  if (!BARE_ASK.test(asked)) return asked || null;
  // A command keeps its rows: joined, it would read as another one.
  return [rows(above(ask[0])).join("\n"), asked].filter(Boolean).join("\n\n");
}

/** Prose rows as lines: a wrapped row joins the one above, blank rows part paragraphs. */
function unwrap(rows: string[]): string {
  const out: string[] = [];
  rows.forEach((row, i) => {
    if (row && i > 0 && rows[i - 1] && !OWN_LINE.test(row)) out[out.length - 1] += ` ${row}`;
    else out.push(row);
  });
  return out.join("\n").replace(/\n{3,}/g, "\n\n").trim();
}

/**
 * What a prompt on screen is about, in a line: the paragraph just above its
 * choices (the command, the file), past generic lines like "Do you want to
 * proceed?". For a prompt known only from the screen, whose summary says nothing.
 */
export function promptContext(lines: string[], lookback = 25): string | null {
  const tail = lines.slice(Math.max(0, lines.length - lookback));
  const first = firstOption(tail);
  if (first < 0) return null;
  const para: string[] = [];
  for (let i = first - 1; i >= 0 && para.length < 3; i--) {
    const text = tail[i].replace(BORDER, "").trim();
    if (!text) {
      if (para.length) break;
      continue;
    }
    if (GENERIC.test(text)) {
      if (para.length) break;
      continue;
    }
    if (NUMBERED.test(tail[i]) || POINTED.test(tail[i])) break;
    para.unshift(text.replace(/^\$\s+/, ""));
  }
  if (!para.length) return null;
  const line = para.join(" — ");
  return line.length > 140 ? `${line.slice(0, 139)}…` : line;
}

/** A summary that says nothing about what is being asked. */
export function weakSummary(summary: string | null | undefined): boolean {
  return !summary || /^(bell|screen|needs input)$/i.test(summary.trim());
}

/** A prompt Allow all can answer: its session, host and plain yes. */
export interface AllowRow {
  item: QueueItem;
  host: string;
  key: string;
  choices: Choice[];
  yes: Choice;
  about: string | null;
}

/** The prompts waiting for a plain yes on home and every connected host
 * (#507), home's first. `prompts` is keyed by `sessionKey`; each row is
 * answered on its own host. */
export function allowRows(
  queues: { host: string; queue: QueueItem[] }[],
  prompts: Record<string, { choices: Choice[]; context: string | null }>,
): AllowRow[] {
  return queues.flatMap(({ host, queue }) =>
    queue
      .filter((q) => q.status.state === "needs_input")
      .flatMap((q) => {
        const key = sessionKey(q.session, host);
        const choices = prompts[key]?.choices ?? [];
        const yes = plainYes(choices);
        if (!yes) return [];
        const about = weakSummary(q.status.summary) ? (prompts[key]?.context ?? q.status.summary) : q.status.summary;
        return [{ item: q, host, key, choices, yes, about }];
      }),
  );
}
