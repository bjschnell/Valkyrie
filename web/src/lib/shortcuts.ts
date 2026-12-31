// The keys the web app answers to (#189), said once so the '?' sheet can show
// them and, later, the command palette can offer them. A page's plain keys are
// PAGE_KEYS, and the pages bind them with usePageKeys (lib/pageKeys.ts),
// which TypeScript holds to exactly this table: a key bound but not listed, or
// listed but not bound, doesn't compile. What a plain key can't say (Ctrl chords,
// a composer's own keys) is in ALSO, by hand.

import type { KeyLike } from "./termkeys";

/** One thing a key does. `keys` are alternatives; each is the caps to press, in order. */
export interface Shortcut {
  keys: string[][];
  does: string;
}

export interface Section {
  title: string;
  shortcuts: Shortcut[];
}

/** The pages a route can be (App's `Route["page"]`). */
export type PageKey =
  | "inbox"
  | "everyone"
  | "chat"
  | "new"
  | "start"
  | "settings"
  | "connections"
  | "backlog"
  | "work"
  | "decisions"
  | "decision-review"
  | "docs"
  | "past"
  | "wiki"
  | "supervisor"
  | "doc"
  | "item"
  | "session"
  | "review"
  | "run"
  | "watch"
  | "reports"
  | "report"
  | "jobs"
  | "job"
  | "job-form";

/** Whether a key press toggles the sheet: a bare `?`, never while you're typing. */
export function shortcutsKey(e: KeyLike, target: Element | null): boolean {
  if (e.key !== "?" || e.ctrlKey || e.metaKey || e.altKey || e.altGraph) return false;
  return !target?.closest?.("textarea, input, select, [contenteditable]");
}

/** Keys that work wherever you are: the same fingers as the TUI's (docs/keys.md). */
function everywhere(mac: boolean): Section {
  const alt = mac ? "Option" : "Alt";
  const mod = mac ? "⌘" : "Ctrl";
  return {
    title: "Everywhere",
    shortcuts: [
      { keys: [[mod, "K"], ...(mac ? [] : [["Ctrl", "Shift", "K"]])], does: "Command palette (Ctrl+Shift+K from a terminal)" },
      { keys: [["?"]], does: "This sheet (from a terminal, through the palette)" },
      { keys: [[alt, "J"], [alt, "K"]], does: "Next, previous session" },
      { keys: [[alt, "N"]], does: "Go through everyone who needs you, one after another" },
      { keys: [[alt, "P"]], does: "Back to the last session" },
      { keys: [[alt, "H"]], does: "Home, from a session" },
      { keys: [[alt, "1…9"]], does: "Jump to that session" },
      { keys: [["g", "i"], ["g", "w"], ["g", "b"], ["g", "c"], ["g", "j"], ["g", "m"], ["g", "h"]], does: "Home, Flow, Backlog, Chat, Jobs, Memory, History (in a session, only in a window with room for the list beside it, where g on its own waits a moment)" },
    ],
  };
}

const ctrlEnter = (mac: boolean, does: string): Shortcut => ({ keys: [[mac ? "⌘" : "Ctrl", "Enter"]], does });

/**
 * The plain keys of each page, by the `KeyboardEvent.key` they arrive as, and what
 * each does. Keys that share a description show as one row ("j or k").
 */
export const PAGE_KEYS = {
  inbox: {
    j: "Pick the next, previous item or session",
    k: "Pick the next, previous item or session",
    Enter: "Open it",
    o: "Open it",
    Escape: "Close the picked item, back to the composer",
    "<": "Move the picked session up, down the list, here and in the TUI's tabs",
    ">": "Move the picked session up, down the list, here and in the TUI's tabs",
    r: "Review its changes",
    n: "New session: the composer beside the list (Enter starts the task in its own worktree, Esc leaves it and keeps what's typed), or the launcher",
    b: "Backlog",
    d: "Memory (decisions, skills, policies)",
    a: "What agents did while you were gone",
    h: "History (what happened, to search and resume)",
    s: "Supervisor",
    O: "Open the orchestrator, the agent that oversees all your sessions",
    "/": "Type in the composer when it shows, else search session history",
    ",": "Settings",
    f: "Watch the picked session, or stop watching it",
    F: "Watch: the sessions you watch, side by side, live",
  },
  watch: {
    j: "Pick the next, previous session",
    k: "Pick the next, previous session",
    Enter: "Open it",
    f: "Stop watching it",
    "/": "Write to it",
    Escape: "Back to Home",
    q: "Back to Home",
  },
  session: {
    j: "Scroll down, up",
    k: "Scroll down, up",
    g: "Top, bottom",
    G: "Top, bottom",
    i: "Write to the agent",
    t: "Switch between chat and terminal",
    r: "Review its changes",
    f: "Watch it, or stop watching it",
    D: "Docs this session wrote and files its branch changed, beside it: j and k pick one (in one, scroll), Enter reads it, Esc goes back, then closes; C swaps to its changes",
    C: "Its changes since the last commit, beside it, read again as they land: j and k pick a file, Enter opens or closes it, Esc closes; D swaps to its docs",
    m: "A chat: move it to a project, where a session in the repo starts on its summary",
    q: "Back to where you opened it",
  },
  run: {
    m: "Merge it, as you",
    c: "Comment: its session hears it as its next prompt",
    ArrowRight: "Skip it, for this run",
    o: "Open it on GitHub",
    j: "Next, previous file",
    k: "Next, previous file",
    Enter: "Open or close the file",
    Escape: "Back to Home",
  },
  review: {
    j: "Next, previous file",
    k: "Next, previous file",
    o: "Open or close the file",
    r: "Reload",
    i: "Write to the agent",
    q: "Back to the session",
  },
  backlog: {
    j: "Pick the next, previous item in a lane",
    k: "Pick the next, previous item in a lane",
    h: "Pick from the lane to the left, right",
    l: "Pick from the lane to the left, right",
    "<": "Move it up, down in its lane",
    ">": "Move it up, down in its lane",
    Enter: "Open or close it",
    "/": "Search (Enter goes to what it found, Esc in the box clears it)",
    Escape: "Close it, then clear the search",
    n: "Write an item down",
    a: "Write an item down",
    q: "Back to Home, or to the session that led here",
  },
  work: {
    j: "Pick the next, previous one",
    k: "Pick the next, previous one",
    h: "In Features, go to the list, the tree",
    l: "In Features, go to the list, the tree",
    Enter: "Open it (in Flow, on a feature with no feature orchestrator: start one)",
    Escape: "Close it, or unpick",
    t: "In Flow, tiles or rows",
    n: "Write an item down",
    a: "Write an item down",
    q: "Back to Home, or to the session that led here",
  },
  decisions: {
    j: "Pick the next, previous one",
    k: "Pick the next, previous one",
    Enter: "Open or close it",
    Escape: "Close it, or go back",
    "/": "Filter",
    q: "Go back",
  },
  "decision-review": {
    j: "Pick the next, previous decision",
    k: "Pick the next, previous decision",
    Enter: "Open or close its text",
    a: "Keep it: it still holds, and its review date starts over",
    e: "Reword it",
    x: "Retire it (press twice)",
    p: "Pin it to every session's block, or unpin it",
    A: "Keep every one in its group: due for a check, or no evidence either way",
    Escape: "Close it, or go back",
    q: "Go back",
  },
  docs: { q: "Back to Home", Escape: "Back to Home" },
  doc: { q: "Back to the list", Escape: "Back to the list" },
  settings: { q: "Go back", Escape: "Go back" },
  connections: {
    j: "Pick the next, previous host",
    k: "Pick the next, previous host",
    Enter: "Show what you can do with it",
    a: "Add a host",
    q: "Go back",
    Escape: "Unpick it, or go back",
  },
  past: {
    j: "Pick the next, previous one",
    k: "Pick the next, previous one",
    Enter: "Open it, resume it, or its PR",
    "/": "Search",
    Escape: "Clear the search, or go back (Esc in the box clears it)",
    q: "Go back",
  },
  wiki: { q: "Go back (from a page, to the list)", Escape: "Go back (from a page, to the list)" },
  supervisor: { q: "Go back", Escape: "Go back", c: "Open the orchestrator, starting it if none runs" },
  reports: {
    j: "Pick the next, previous report",
    k: "Pick the next, previous report",
    Enter: "Open it",
    o: "Open it",
    Escape: "Unpick it, or go back",
    q: "Go back",
  },
  report: {
    q: "Go back",
    Escape: "Go back",
    s: "Open the run's session, while it's there",
    o: "Open its job",
    r: "Run its job again",
    c: "Reply: start a chat about it",
  },
  chat: {
    j: "Pick the next, previous chat",
    k: "Pick the next, previous chat",
    Enter: "Open it",
    "/": "Search your chats",
    n: "Start a new chat",
    Escape: "Clear the search, or unpick",
  },
  jobs: {
    j: "Pick the next, previous job",
    k: "Pick the next, previous job",
    Enter: "Open it",
    o: "Open it",
    a: "Add a job",
    Escape: "Unpick it, or go back",
  },
  job: {
    j: "Pick the next, previous run",
    k: "Pick the next, previous run",
    Enter: "Open the run's report, or its session",
    r: "Run it now",
    R: "Retry the failed run",
    p: "Pause or resume it",
    e: "Edit it",
    Escape: "Unpick it, or go back",
    q: "Go back",
  },
} as const satisfies Partial<Record<PageKey, Record<string, string>>>;

/** The pages whose plain keys are in PAGE_KEYS. */
export type KeyedPage = keyof typeof PAGE_KEYS;

const TITLE: Record<PageKey, string> = {
  inbox: "Home",
  chat: "Chat",
  new: "New session",
  start: "Start agents",
  settings: "Settings",
  connections: "Connections",
  backlog: "Backlog",
  work: "Flow, Features",
  decisions: "Memory",
  "decision-review": "Memory: Check-up",
  docs: "Docs",
  past: "History",
  wiki: "Wiki",
  supervisor: "Supervisor",
  doc: "Docs",
  item: "Item",
  session: "Session",
  review: "Review",
  everyone: "Everyone who needs you",
  run: "Review run",
  watch: "Watch",
  reports: "Reports",
  report: "Report",
  jobs: "Jobs",
  job: "Job",
  "job-form": "Job",
};

/** How a key reads on a keycap. */
const CAP: Record<string, string[]> = { Escape: ["Esc"], G: ["Shift", "G"], D: ["Shift", "D"], F: ["Shift", "F"], R: ["Shift", "R"], A: ["Shift", "A"], O: ["Shift", "O"] };

/** What the keys do on `page`, and then what they do everywhere. */
export function sections(page: PageKey, mac: boolean): Section[] {
  const shortcuts = [...plain(page), ...(ALSO[page]?.(mac) ?? [])];
  return [...(shortcuts.length ? [{ title: TITLE[page], shortcuts }] : []), everywhere(mac)];
}

/** A page's PAGE_KEYS as rows: keys with the same words are one row. */
function plain(page: PageKey): Shortcut[] {
  const keys: Record<string, string> | undefined = (PAGE_KEYS as Record<string, Record<string, string>>)[page];
  const rows: Shortcut[] = [];
  for (const [key, does] of Object.entries(keys ?? {})) {
    const cap = CAP[key] ?? [key];
    const row = rows.find((r) => r.does === does);
    if (row) row.keys.push(cap);
    else rows.push({ keys: [cap], does });
  }
  return rows;
}

/** What a plain key can't say, by hand. */
const ALSO: Partial<Record<PageKey, (mac: boolean) => Shortcut[]>> = {
  session: () => [
    { keys: [["Ctrl", "D"], ["Ctrl", "U"]], does: "Scroll half a page" },
    { keys: [["Enter"]], does: "Send, from the composer (Shift+Enter for a new line, Esc to leave it)" },
    { keys: [["Ctrl", "Shift", "Enter"]], does: "Give the keyboard back from the terminal" },
    { keys: [["Ctrl", "Shift", "C"], ["Ctrl", "Shift", "V"]], does: "Copy, paste in the terminal" },
  ],
  item: (mac) => [ctrlEnter(mac, "Save"), { keys: [["Esc"]], does: "Beside the backlog: from the form back to the item" }],
  inbox: (mac) => [
    { keys: [["Shift", "Enter"]], does: "In the composer: another line (several lines open Start agents)" },
    ctrlEnter(mac, "In the composer: file it to the backlog instead"),
    { keys: [["#"]], does: "In the composer: find a backlog item by number or title" },
  ],
  new: (mac) => [ctrlEnter(mac, "Start it")],
  start: (mac) => [
    ctrlEnter(mac, "Start them all"),
    { keys: [["Enter"]], does: "Add the task typed, or on a line: start them all" },
    { keys: [["j"], ["k"]], does: "Next, previous line or backlog item" },
    { keys: [["d"], [mac ? "⌘" : "Ctrl", "Backspace"]], does: "Drop the line" },
    { keys: [["Esc"]], does: "Back to the box, or close and keep the lines in the composer" },
  ],
  doc: (mac) => [ctrlEnter(mac, "Save, when editing")],
  watch: () => [{ keys: [["1…9"]], does: "Answer the picked session with that choice" }],
};
