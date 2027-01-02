import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { Backlog, ItemPage } from "./components/Backlog";
import { DecisionList } from "./components/DecisionList";
import { HistoryView } from "./components/History";
import { ReportsView, ReportView } from "./components/Reports";
import { JobForm, JobPage, JobsView } from "./components/Jobs";
import { ChatSection } from "./components/Chats";
import { WikiView } from "./components/Wiki";
import { SupervisorView } from "./components/Supervisor";
import { Watch } from "./components/Watch";
import { Work } from "./components/Work";
import { DocView, DocsList } from "./components/Docs";
import { Inbox } from "./components/Inbox";
import { Launcher } from "./components/Launcher";
import { StartAgents } from "./components/StartAgents";
import { HomePane } from "./components/Composer";
import { Everyone } from "./components/Everyone";
import { Outdated } from "./components/Outdated";
import { Pair } from "./components/Pair";
import { ReviewView } from "./components/Review";
import { ReviewRun } from "./components/ReviewRun";
import { SessionView } from "./components/SessionView";
import { MAC, useDesktop, useWide } from "./components/Terminal";
import { chord, chordTarget } from "./lib/chords";
import { useSectionKeys } from "./lib/sectionKeys";
import { showNeeds, showPage } from "./lib/badge";
import { findItem, itemAddress } from "./lib/itemLink";
import { pageName } from "./lib/pageName";
import { OriginContext, stamp, stamped, takeLed, type Origin } from "./lib/origin";
import { isRecord, RecordCard, useAttention, type RecordItem } from "./components/Attention";
import { needsCount, unblocking } from "./lib/attention";
import { atWork, needing, nobody, step, UpNextContext, type Run } from "./lib/needing";
import { follow, typingIn } from "./lib/follow";
import { chatHash, HASH, memoryShelf, moved, parseChatHash, parseFeatureHash, parsePairHash, parseRunHash, parseThing, type MemoryShelf, type Thing } from "./lib/routes";
import { ALL, HOME, parseSessionHash, sessionKey } from "./lib/fleet";
import { paletteKey } from "./lib/palette";
import { parseReportHash } from "./lib/reports";
import { shortcutsKey } from "./lib/shortcuts";
import { Palette } from "./components/Palette";
import { Shortcuts } from "./components/Shortcuts";
import { Settings } from "./components/Settings";
import { OfflineBanner } from "./components/states";
import { Toast } from "./components/Toast";
import { Rail, TabBar, type NavKey } from "./components/Nav";
import { close, connect, findSession, itemsOn, open, pickHost, pickJobsHost, toast, useApp } from "./store";
import { getJson } from "./lib/api";
import { keyed } from "./lib/input";
import { setPacks, type Pack } from "./lib/theme";
import { pageTransition } from "./lib/glide";

export type Route =
  | { page: "inbox" }
  | { page: "everyone" }
  | { page: "chat" }
  | { page: "chat-session"; id: number; host: string }
  | { page: "chat-past"; key: string; host: string }
  | { page: "new" }
  | { page: "start" }
  | { page: "settings" }
  | { page: "connections"; pair?: string }
  | { page: "backlog" }
  | { page: "work"; tab: "flow" | "features"; feature?: number }
  | { page: "decisions"; shelf: MemoryShelf | null }
  | { page: "docs" }
  | { page: "past"; find: boolean }
  | { page: "wiki" }
  | { page: "supervisor" }
  | Thing
  | { page: "session"; id: number; host: string }
  | { page: "review"; id: number; host: string }
  | { page: "run"; pr?: string }
  | { page: "watch" }
  | { page: "reports" }
  | { page: "report"; id: number; host: string }
  | { page: "jobs" };

/**
 * `#/s/12` is session 12, `#/s/12/review` its changes, `#/new` the home composer
 * beside the Inbox when there's room (the launcher when there isn't), `#/start` Start agents over the Inbox,
 * `#/everyone` where an Alt+N run through who needs you ends, `#/settings` settings, `#/backlog` the backlog, `#/work` Flow, the work under way, with the Backlog's Features at `#/work/features`
 * (`#/work/features/12`: the feature item 12 is in) and Home's Watch at `#/work/watch`,
 * `#/backlog/new` and `#/backlog/3` writing an item down and changing item 3.
 * Memory (`#/memory`: decisions) has the tabs `#/memory/skills`, `/policies`, `/habits`, `#/memory/docs`
 * (and `#/memory/docs/12`, one doc by its key, never a path) and `#/memory/wiki`. History
 * (`#/history`: past sessions to resume) has `#/history/summary`, `#/history/search` and
 * `#/history/supervisor`, and `#/history/reports` (one is `#/report/7`, or `#/report/7@box` on another host). The pages those used to be (`#/docs`, `#/summary`…) redirect (lib/routes.ts).
 */
function route(): Route {
  const to = moved(location.hash);
  // In place, so Back doesn't land on the old address and bounce.
  if (to) history.replaceState(history.state, "", to);
  const hash = location.hash;
  const m = parseSessionHash(hash);
  // Another host's changes aren't read through the home server yet: its session.
  if (m) return { page: m.review ? "review" : "session", id: m.id, host: m.host };
  if (hash === "#/new") return { page: "new" };
  if (hash === HASH.chat) return { page: "chat" };
  const chat = parseChatHash(hash);
  if (chat) return "id" in chat ? { page: "chat-session", ...chat } : { page: "chat-past", ...chat };
  if (hash === HASH.start) return { page: "start" };
  const run = parseRunHash(hash);
  if (run) return { page: "run", ...run };
  if (hash === HASH.everyone) return { page: "everyone" };
  if (hash === HASH.settings) return { page: "settings" };
  if (hash === HASH.connections) return { page: "connections" };
  const pair = parsePairHash(hash);
  if (pair) return { page: "connections", pair };
  if (hash === HASH.watch) return { page: "watch" };
  if (hash === HASH.backlog) return { page: "backlog" };
  const feature = parseFeatureHash(hash);
  if (feature !== undefined) return { page: "work", tab: "features", feature: feature ?? undefined };
  if (hash === HASH.flow) return { page: "work", tab: "flow" };
  const shelf = memoryShelf(hash);
  if (shelf !== undefined) return { page: "decisions", shelf };
  if (hash === HASH.docs) return { page: "docs" };
  if (hash === HASH.wiki) return { page: "wiki" };
  if (hash === HASH.history) return { page: "past", find: false };
  if (hash === HASH.search) return { page: "past", find: true };
  if (hash === HASH.supervisor) return { page: "supervisor" };
  if (hash === HASH.reports) return { page: "reports" };
  if (hash === HASH.jobs) return { page: "jobs" };
  // A thing on another host ends with `@box` (#492): its own host, whatever is picked.
  const thing = parseThing(hash);
  if (thing) return thing;
  // A job whose name doesn't decode is no job.
  if (hash.startsWith("#/job/")) return { page: "jobs" };
  // Another host's report ends with `@box` too (#503).
  const rep = parseReportHash(hash);
  if (rep) return { page: "report", ...rep };
  return { page: "inbox" };
}

/** Which of the seven sections a page is in. */
function navKey(r: Route): NavKey | null {
  switch (r.page) {
    case "inbox":
    case "everyone":
    case "session":
    case "review":
    case "run":
    case "watch":
      return "inbox";
    case "work":
      return r.tab === "flow" ? "flow" : "backlog";
    case "chat":
    case "chat-session":
    case "chat-past":
      return "chat";
    case "backlog":
    case "item":
      return "backlog";
    case "decisions":
    case "docs":
    case "doc":
    case "wiki":
      return "memory";
    case "jobs":
    case "job":
    case "job-form":
      return "jobs";
    case "past":
    case "supervisor":
    case "reports":
    case "report":
      return "history";
    case "settings":
    case "connections":
      return "settings";
    case "new":
    case "start":
      return "inbox";
  }
}

/** A session's page, or its changes: what's opened from somewhere. */
const onSession = (r: Route) => r.page === "session" || r.page === "review";

/** The page a session is opened from (#749), `left` its address: null for Home's
 * Sessions, which stay beside it. Its Watch is a page to go back to (#750). */
function originOf(from: Route, left: string): Origin | null {
  const section = navKey(from);
  if (section === null || (section === "inbox" && from.page !== "watch")) return null;
  const s = useApp.getState();
  if (from.page === "item") {
    const item = itemsOn(s, from.host).find((i) => i.id === from.id);
    // Not back to a blank form, nor one that's done with: the board, or the item to read.
    if (!item) return { hash: HASH.backlog, label: "Backlog", section, direct: left === HASH.backlog };
    const hash = itemAddress(item, itemsOn(s, from.host), from.host);
    return { hash, label: `#${item.number}`, section, direct: left === hash };
  }
  return { hash: left, label: pageName(from, s, left), section, direct: true };
}

/** Pages reached from the nav, where a phone shows its tab bar. Deeper pages
 * (a session, a doc, an item) keep their back arrow and the whole screen. */
const TOP = new Set<Route["page"]>(["inbox", "chat", "watch", "backlog", "work", "docs", "decisions", "past", "wiki", "supervisor", "reports", "jobs", "settings", "connections"]);

/** The backlog's board, with an item beside it or not. */
const onBoard = (r: Route) => r.page === "backlog" || r.page === "item";

/** How deep a page is, so a transition knows forward from back. */
const depth = (r: Route) => (TOP.has(r.page) ? 0 : r.page === "review" ? 2 : 1);

export function App() {
  const token = useApp((s) => s.token);
  const status = useApp((s) => s.status);
  const [raw, setAt] = useState(route);
  // Where the open session was opened, when that wasn't Home (#749), or the session
  // that led to the page open (#752).
  const [origin, setOrigin] = useState<Origin | null>(null);
  const originRef = useRef(origin);
  // An item's address has its number (#725): which item that is, its host's items say.
  // Once known it stays, if the item then moves to another repository and number.
  const named = useApp((s) => (raw.page === "item" && raw.ref ? (findItem(raw.ref, itemsOn(s, raw.host))?.id ?? 0) : 0));
  const found = useRef({ raw, id: named });
  if (found.current.raw !== raw || !found.current.id) found.current = { raw, id: named };
  const itemId = found.current.id;
  const at = useMemo<Route>(() => (raw.page === "item" && raw.ref ? { ...raw, id: itemId } : raw), [raw, itemId]);
  const atRef = useRef(at);
  atRef.current = at;
  // With the room for it, the session list stays beside the open session.
  const wide = useWide();
  const wideRef = useRef(wide);
  wideRef.current = wide;

  // A thing on a host is that host's screen too: Back to its list shows the
  // same host (#492). Waits for the host list on a fresh load.
  const thingHost = at.page === "item" || at.page === "doc" || at.page === "job" || at.page === "job-form" ? at.host : null;
  const hostKnown = useApp((s) => thingHost !== null && (thingHost === HOME || !!s.hosts[thingHost]));
  // Jobs keeps a pick of its own (#521): all hosts stays all hosts, since that
  // list shows the job too; a single-host pick follows the job's host.
  const jobThing = at.page === "job" || at.page === "job-form";
  useEffect(() => {
    if (thingHost === null || !hostKnown) return;
    if (!jobThing) pickHost(thingHost);
    else if (useApp.getState().jobsPicked !== ALL) pickJobsHost(thingHost);
  }, [thingHost, hostKnown, jobThing]);

  // An item's address shows its number, however it was opened: an id's turns into
  // it in place, so Back and old links are none the wiser.
  const address = useApp((s) => {
    if (at.page !== "item" || !at.id) return null;
    const items = itemsOn(s, at.host);
    const item = items.find((i) => i.id === at.id);
    return item ? itemAddress(item, items, at.host, at.edit) : null;
  });
  useEffect(() => {
    if (address === null || at.page !== "item" || location.hash === address) return;
    // Already on the way to another page: that address isn't this item's to change.
    const now = parseThing(location.hash);
    if (now?.page !== "item" || now.host !== at.host || now.edit !== at.edit) return;
    const id = now.ref && raw.page === "item" && now.ref.folder === raw.ref?.folder && now.ref.number === raw.ref.number ? at.id : now.id;
    if (id === at.id) history.replaceState(history.state, "", address);
  }, [address, at, raw]);

  // The session the right pane opened by itself (#248), while it's followed.
  const followed = useRef<{ pending: number | null; id: number | null }>({ pending: null, id: null });

  useEffect(() => {
    // A session the app loads on goes back to Home, and says so if you come to it again.
    if (onSession(atRef.current)) stamp(null);
    const onHash = (e: HashChangeEvent) => {
      const next = route();
      const from = atRef.current;
      let opened: Origin | null = null;
      const led = takeLed();
      const kept = stamped();
      if (!onSession(next)) {
        opened = kept ?? led;
        if (!kept && led) stamp(led);
      } else {
        // From one session to the next, or to its changes, it's still where you opened the first.
        if (kept !== undefined) opened = kept;
        else if (onSession(from)) opened = originRef.current && { ...originRef.current, direct: false };
        else opened = originOf(from, new URL(e.oldURL).hash);
        if (kept === undefined) stamp(opened);
      }
      originRef.current = opened;
      const show = () => {
        setAt(next);
        setOrigin(opened);
      };
      // Any other move (a click, a chord, Back) is yours, and ends the following.
      const f = followed.current;
      f.id = next.page === "session" && next.id === f.pending ? f.pending : null;
      f.pending = null;
      const swap = () => flushSync(show);
      // A transition between pages, for a tap or a click. A move a key made
      // (g i, Enter, Alt+J/K) is instant (#198); so is one on a device asking
      // for less motion, and stepping between sessions.
      if (
        !document.startViewTransition ||
        keyed() ||
        matchMedia("(prefers-reduced-motion: reduce)").matches ||
        (from.page === "session" && next.page === "session") ||
        // The board stays put while an item opens beside it (#723).
        (wideRef.current && onBoard(from) && onBoard(next))
      ) {
        show();
        return;
      }
      const d = depth(next) - depth(from);
      pageTransition(d > 0 ? "forward" : d < 0 ? "back" : "fade", swap);
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  // A new page takes the keyboard to its heading, so a screen reader says where
  // you are and Tab starts from the top of it (#188). Not on the first load,
  // and not when the page already put you in a field (search, a new item).
  const first = useRef(true);
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    if (document.activeElement?.closest("input, textarea, select, [contenteditable]")) return;
    // Beside the session list, the open pane's heading is the new page's.
    const heading = document.querySelector<HTMLElement>(".split-pane h1") ?? document.querySelector<HTMLElement>("h1");
    if (!heading) return;
    heading.tabIndex = -1;
    heading.focus({ preventScroll: true });
  }, [raw]);

  useEffect(() => {
    if (token) connect();
  }, [token]);

  // This machine's theme packs: they need the device's token. Again on every
  // connect: a restarted `valk web` serves pack modules under a new key.
  useEffect(() => {
    if (!token || status !== "open") return;
    getJson<Pack[]>(token, "/api/themes").then(setPacks, () => {
      // An older `valk web`, or none: the built-in looks are all there is.
    });
  }, [token, status]);

  // A session's page and its review both keep it open (its screen has the prompt).
  // So does a chat opened in the Chat section (#452).
  const shown = at.page === "session" || at.page === "review" || at.page === "chat-session" ? at : null;
  const shownId = shown?.id ?? null;
  const shownHost = shown?.host ?? HOME;
  useEffect(() => {
    if (shownId === null) void close();
    else void open(shownId, shownHost);
  }, [shownId, shownHost]);
  // A chat opens in Chat however you got to it (#530): its card in Needs you, a
  // push, a chord. In place, so Back goes where you came from.
  const chatAt = useApp((s) => at.page === "session" && findSession(s, at.id, at.host)?.kind === "chat");
  useEffect(() => {
    if (chatAt && at.page === "session") location.replace(chatHash(at.id, at.host));
  }, [chatAt, at]);
  // A session that ended and left the list takes its page with it (#636), as in
  // the TUI. Its review stays up while you read it, and a chat's page goes to
  // its transcript (Chats). In place: Back must not land on it again.
  const gone = useApp((s) => s.openGone && at.page === "session" && s.openId === at.id && s.openHost === at.host);
  useEffect(() => {
    if (gone) location.replace(originRef.current?.hash ?? "#/");
  }, [gone]);
  // The chords and following the queue go by home's sessions: another host's
  // open session is none of theirs.
  const openId = shownHost === HOME ? shownId : null;

  // On a desktop keyboard the TUI's Alt chords move between sessions, from
  // anywhere: the terminal leaves them alone even while it has the keyboard.
  const desktop = useDesktop();
  // The sessions you've been on, latest last, for Alt-P.
  const seen = useRef<{ open: number | null; recent: number[] }>({ open: null, recent: [] });
  if (seen.current.open !== openId) {
    const recent = seen.current.recent.filter((id) => id !== openId);
    seen.current = { open: openId, recent: openId === null ? recent : [...recent, openId] };
  }
  const paired = !!token && status !== "unpaired" && status !== "outdated";
  // Who needs you, on the app icon and the tab title (#187): the attention
  // queue's one number, sessions and records alike (#251, #687).
  const attn = useAttention();
  const needs = needsCount(attn);
  // Alt+N's run through who needs you (#760): the one going on, everyone the last one
  // showed, and everyone any has. In the queue's order, for its key handler.
  const needingRun = useRef<Run | null>(null);
  const [ran, setRan] = useState<{ shown: number[]; kept: number[] }>({ shown: [], kept: [] });
  const kept = useRef<number[]>([]);
  const attnNow = useRef(attn);
  attnNow.current = attn;
  /** Where Alt+N goes from here, with everyone shown so far. */
  const nextNeeding = (not: number[] = []) => {
    const here = seen.current.open;
    // The one you're on counts as shown from here on, blocked and read or not.
    const known = here === null ? kept.current : [...new Set([...kept.current, here])];
    return { here, known, next: step(needingRun.current, here, needing(attnNow.current, useApp.getState().sessions, known).filter((id) => !not.includes(id))) };
  };
  const goNeeding = (said?: string, not?: number[]) => {
    const { here, known, next } = nextNeeding(not);
    needingRun.current = next.to === "session" ? next.run : null;
    if (next.to === "nowhere") return toast(said ?? nobody(next.here, atWork(useApp.getState().sessions).length));
    kept.current = next.to === "session" ? [...new Set([...known, next.run.at])] : known;
    if (next.to === "end") setRan({ shown: next.shown, kept: kept.current });
    const hash = next.to === "end" ? HASH.everyone : `#/s/${next.run.at}`;
    if (said) useApp.setState({ said: { text: said, at: Date.now() }, landed: Date.now() });
    // Stepping is one place in the browser's history, as below.
    if (here !== null || atRef.current.page === "everyone") location.replace(hash);
    else location.hash = hash;
  };
  const goNow = useRef(goNeeding);
  goNow.current = goNeeding;
  // The same for a button, which says who that is (#761).
  useApp((s) => s.sessions);
  const { next } = nextNeeding();
  const upTo: number | "end" | null = next.to === "session" ? next.run.at : next.to === "end" ? "end" : null;
  const upNext = useMemo(() => ({ to: upTo, go: () => goNow.current(), on: (said: string, not?: number[]) => goNow.current(said, not) }), [upTo]);
  useEffect(() => showNeeds(paired ? needs : 0), [paired, needs]);
  const name = useApp((s) => pageName(at, s, location.hash));
  useEffect(() => showPage(paired ? name : null), [paired, name]);
  useEffect(() => {
    if (!desktop || !paired) return;
    const onKey = (e: KeyboardEvent) => {
      const pressed = chord(
        {
          key: e.key,
          code: e.code,
          ctrlKey: e.ctrlKey,
          altKey: e.altKey,
          shiftKey: e.shiftKey,
          metaKey: e.metaKey,
          altGraph: e.getModifierState("AltGraph"),
        },
        MAC,
      );
      if (!pressed) return;
      // In a text field a Mac's Option types (£, ∆, π): those are the field's.
      if (MAC && (e.target as HTMLElement).closest?.("textarea:not(.typing-field), input, [contenteditable]")) return;
      // The browser has uses for some of these (Alt+1 is its first tab on Linux).
      e.preventDefault();
      const { sessions } = useApp.getState();
      if (pressed.go === "needs") return goNow.current();
      if (pressed.go === "home" && atRef.current.page === "everyone") {
        location.hash = HASH.inbox;
        return;
      }
      const to = chordTarget(pressed, {
        sessions: sessions.map((s) => s.id),
        open: seen.current.open,
        recent: seen.current.recent,
      });
      if (to === "home") location.hash = "#/";
      // Stepping through sessions is one place in the browser's history, not a trail.
      else if (to && seen.current.open !== null) location.replace(`#/s/${to.session}`);
      else if (to) location.hash = `#/s/${to.session}`;
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [desktop, paired]);

  // The command palette (#183): Ctrl+K, or Cmd+K on a Mac, from anywhere on a
  // desktop keyboard. A session's terminal keeps Ctrl+K (kill-line) while it
  // has the keyboard, so Ctrl+Shift+K opens it from there.
  const [palette, setPalette] = useState(false);
  const closePalette = useCallback(() => setPalette(false), []);
  useEffect(() => {
    if (!desktop || !paired) return;
    const onKey = (e: KeyboardEvent) => {
      const terminal = !!document.querySelector(".typing-field") && !(e.target as Element | null)?.closest?.(".palette");
      const pressed = {
        key: e.key,
        code: e.code,
        ctrlKey: e.ctrlKey,
        altKey: e.altKey,
        shiftKey: e.shiftKey,
        metaKey: e.metaKey,
        altGraph: e.getModifierState("AltGraph"),
      };
      if (e.repeat || !paletteKey(pressed, MAC, terminal)) return;
      // The browser's own Ctrl+K is its search bar.
      e.preventDefault();
      setPalette((p) => !p);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [desktop, paired]);
  useEffect(() => {
    if (!desktop || !paired) setPalette(false);
  }, [desktop, paired]);

  // g then a letter goes to a section, but not on a review or a session with the
  // window to itself: g is the page's own there (top of the screen). A session beside
  // the list may be one Home opened by itself, so there g waits for the letter (#633).
  const session = at.page === "session";
  useSectionKeys(desktop && paired && at.page !== "review" && (!session || wide), session);

  // The '?' sheet (#189): the keys of the page you're on, from anywhere you
  // aren't typing (a terminal that has the keyboard is typing: the palette's
  // "Keyboard shortcuts" opens it there).
  const [sheet, setSheet] = useState(false);
  const closeSheet = useCallback(() => setSheet(false), []);
  const openSheet = useCallback(() => {
    // After the palette has handed the keyboard back, so the sheet gives it back there.
    setTimeout(() => setSheet(true));
  }, []);
  useEffect(() => {
    if (!desktop || !paired) return;
    const onKey = (e: KeyboardEvent) => {
      const pressed = {
        key: e.key,
        code: e.code,
        ctrlKey: e.ctrlKey,
        altKey: e.altKey,
        shiftKey: e.shiftKey,
        metaKey: e.metaKey,
        altGraph: e.getModifierState("AltGraph"),
      };
      if (e.repeat || !shortcutsKey(pressed, e.target as Element | null)) return;
      e.preventDefault();
      setSheet((s) => !s);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [desktop, paired]);
  useEffect(() => {
    if (!desktop || !paired) setSheet(false);
  }, [desktop, paired]);

  // Beside the list, the pane shows the top waiting session rather than
  // nothing, and moves on to the next once a button answered it (#248, #760). With
  // only records waiting, it shows the top one's card (#251).
  // A chat waits on its card: opening it here would leave the Inbox for Chat
  // unasked (#530).
  const waiting = useApp((s) =>
    needing(attn, s.sessions)
      .filter((id) => s.sessions.some((x) => x.id === id && x.kind !== "chat"))
      .join(","),
  );
  // The install's upkeep waits on nobody, so with only that it's the composer (#687).
  const pressed = useApp((s) => s.pressed);
  const topRecord = attn.find((a): a is RecordItem => isRecord(a) && !unblocking(a));
  useEffect(() => {
    if (!wide || !paired || (at.page !== "inbox" && at.page !== "session")) return;
    if (shownHost !== HOME) return;
    const open = at.page === "session" ? at.id : null;
    const queue = waiting ? waiting.split(",").map(Number) : [];
    const typing = typingIn(open, document.querySelector(".split-pane"));
    // Typing in the composer on the bare Inbox: it stays, at its own address.
    if (open === null && typing && queue.length) return location.replace("#/new");
    const to = follow({
      open,
      followed: followed.current.id,
      queue,
      typing,
      pressed: open !== null && pressed === sessionKey(open, HOME),
    });
    if (!to || to.open === open) return;
    followed.current.pending = to.open;
    location.replace(`#/s/${to.open}`);
  }, [wide, paired, at, waiting, pressed]);

  // A rail on a desktop, a tab bar on a phone's top pages.
  const rail = desktop && paired;
  const tabs = !desktop && paired && TOP.has(at.page);
  useEffect(() => {
    const root = document.documentElement;
    root.classList.toggle("with-rail", rail);
    root.classList.toggle("with-tabs", tabs);
    root.dataset.page = at.page;
  }, [rail, tabs, at.page]);
  const chrome = (
    <>
      {rail && <Rail at={(onSession(at) && origin?.section) || navKey(at)} />}
      {tabs && <TabBar at={navKey(at)} />}
      {palette && <Palette onClose={closePalette} onShortcuts={openSheet} />}
      {sheet && <Shortcuts page={at.page === "new" && wide ? "inbox" : at.page === "chat-session" ? (wide ? "chat" : "session") : at.page === "chat-past" ? "chat" : at.page === "decisions" && at.shelf === "check-up" ? "decision-review" : at.page === "item" && wide && at.id !== null && !at.edit ? "backlog" : at.page} onClose={closeSheet} />}
      <OfflineBanner />
      <Toast />
    </>
  );

  if (!token || status === "unpaired") return <Pair />;
  if (status === "outdated") return <Outdated />;
  // Beside the list with nothing picked: the home composer (#275), at `#/new`, or on
  // the bare Inbox when nothing waits, or while you're typing in it.
  const home = wide && (at.page === "new" || at.page === "start" || (at.page === "inbox" && ((!waiting && !topRecord) || typingIn(null, document.querySelector(".home-pane")))));
  // A session opened from another section has the width to itself (#749).
  if (wide && !origin && (at.page === "inbox" || at.page === "everyone" || at.page === "new" || at.page === "start" || at.page === "session" || at.page === "review" || at.page === "run")) {
    return (
      <UpNextContext value={upNext}>
        <div className="split">
          <Inbox beside={shownId === null ? null : sessionKey(shownId, shownHost)} run={at.page === "run"} home={home} pane={at.page === "inbox" && !waiting ? topRecord?.key : null} />
          <div className="split-pane">
            {at.page === "session" && <SessionView id={at.id} host={at.host} />}
            {at.page === "review" && <ReviewView key={`${at.id}@${at.host}`} id={at.id} host={at.host} />}
            {at.page === "run" && <ReviewRun key={at.pr} first={at.pr} />}
            {at.page === "everyone" && <Everyone {...ran} alone={false} />}
            {at.page === "inbox" && !home && !waiting && topRecord && (
              <div className="split-record">
                <RecordCard key={topRecord.key} a={topRecord} />
              </div>
            )}
            {home && <HomePane />}
          </div>
        </div>
        {at.page === "start" && <StartAgents />}
        {chrome}
      </UpNextContext>
    );
  }
  // An item opens in a panel beside the backlog's board when there's room (#252, #723).
  if (wide && (at.page === "backlog" || at.page === "item")) {
    return (
      <OriginContext value={origin}>
        <UpNextContext value={upNext}>
        <Backlog panel={at.page === "item" ? { id: at.id, host: at.host, edit: at.edit ?? false } : null} />
        </UpNextContext>
        {chrome}
      </OriginContext>
    );
  }
  return (
    <OriginContext value={origin}>
      {(at.page === "inbox" || at.page === "start") && <Inbox />}
      {at.page === "start" && <StartAgents />}
      {at.page === "new" && <Launcher />}
      {at.page === "settings" && <Settings />}
      {at.page === "chat" && <ChatSection open={null} />}
      {at.page === "chat-session" && (
        <UpNextContext value={upNext}>
          <ChatSection open={at.id} host={at.host} />
        </UpNextContext>
      )}
      {at.page === "chat-past" && <ChatSection open={null} past={at.key} host={at.host} />}
      {at.page === "connections" && <Settings connections pair={at.pair} />}
      {at.page === "backlog" && <Backlog />}
      {at.page === "work" && <Work tab={at.tab} feature={at.feature} />}
      {at.page === "decisions" && <DecisionList shelf={at.shelf} />}
      {at.page === "docs" && <DocsList />}
      {at.page === "past" && <HistoryView find={at.find} />}
      {at.page === "wiki" && <WikiView />}
      {at.page === "supervisor" && <SupervisorView />}
      {at.page === "reports" && <ReportsView />}
      {at.page === "jobs" && <JobsView />}
      {at.page === "job" && <JobPage key={`${at.name}@${at.host}`} name={at.name} host={at.host} />}
      {at.page === "job-form" && (
        <JobForm key={`${at.name ?? ""}@${at.host}:${at.proposal ?? ""}`} name={at.name} host={at.host} proposal={at.proposal} />
      )}
      {at.page === "report" && <ReportView key={`${at.id}@${at.host}`} id={at.id} host={at.host} />}
      {at.page === "doc" && <DocView key={`${at.key}@${at.host}`} docKey={at.key} host={at.host} />}
      {at.page === "item" && (
        <UpNextContext value={upNext}>
          <ItemPage key={`${at.id ?? "new"}@${at.host}`} id={at.id} host={at.host} edit={at.edit ?? false} />
        </UpNextContext>
      )}
      {at.page === "session" && (
        <UpNextContext value={upNext}>
          <SessionView id={at.id} host={at.host} />
        </UpNextContext>
      )}
      {at.page === "review" && <ReviewView key={`${at.id}@${at.host}`} id={at.id} host={at.host} />}
      {at.page === "run" && <ReviewRun key={at.pr} first={at.pr} />}
      {at.page === "everyone" && <Everyone {...ran} alone />}
      {at.page === "watch" && <Watch />}
      {chrome}
    </OriginContext>
  );
}
