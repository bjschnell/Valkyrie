// One place to move between the app's seven sections (#104, #249, #477, #452, #575, #750):
// Home, Flow, Backlog, Chat, Jobs, Memory and History. A phone gets the first four in a tab bar
// at the thumb, with the rest and Settings under More (#806); a desktop gets a rail with
// New at its head and Settings at its foot. The pages
// inside a section are tabs at the top of it (SectionTabs).

import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { prefetch } from "../cache";
import { HASH } from "../lib/routes";
import { allDocs, decisionCards, pastSessions, supervisorLog, useApp, watchedNow } from "../store";
import { fetchMemory } from "./DecisionList";
import { HostButton } from "./Hosts";
import { useNeedsCount } from "./Attention";
import { Branches, Bubble, Clock, Dots, Gear, List, Pin, Plus, Rewind, Tray } from "./icons";
import { focusComposer } from "./Composer";

export type NavKey = "inbox" | "flow" | "backlog" | "chat" | "jobs" | "memory" | "history" | "settings";

interface Dest {
  key: NavKey;
  hash: string;
  label: string;
  icon: () => ReactNode;
  /** Warms the page's data on hover or press, so it opens with it. */
  warm?: () => void;
}

const DESTS: Record<NavKey, Dest> = {
  inbox: { key: "inbox", hash: HASH.inbox, label: "Home", icon: Tray },
  flow: { key: "flow", hash: HASH.flow, label: "Flow", icon: Branches },
  backlog: { key: "backlog", hash: HASH.backlog, label: "Backlog", icon: List },
  chat: { key: "chat", hash: HASH.chat, label: "Chat", icon: Bubble },
  jobs: { key: "jobs", hash: HASH.jobs, label: "Jobs", icon: Clock },
  memory: { key: "memory", hash: HASH.memory, label: "Memory", icon: Pin, warm: () => prefetch("memory", fetchMemory) },
  history: { key: "history", hash: HASH.history, label: "History", icon: Rewind, warm: () => prefetch("past", pastSessions) },
  settings: { key: "settings", hash: HASH.settings, label: "Settings", icon: Gear },
};

/** The seven sections, down the rail. Jobs (#477)
 * are schedules you manage going forward, where History looks back. Chat
 * (#452) is the assistant's, apart from the Inbox's work. Flow (#538) is how what's
 * under way is going, where the Backlog is what to pick up. */
export const SECTIONS: NavKey[] = ["inbox", "flow", "backlog", "chat", "jobs", "memory", "history"];

/** The phone's tab bar has room for these (#806); its More menu has the others. */
const BAR: NavKey[] = ["inbox", "flow", "backlog", "chat"];
const MORE: NavKey[] = [...SECTIONS.filter((k) => !BAR.includes(k)), "settings"];

/** A section's tabs: what each one is called and where it lives. */
export interface Tab {
  label: string;
  hash: string;
  warm?: () => void;
}

/** Home's tabs (#750): every session, and the ones you watch side by side. */
export const HOME_TABS: Tab[] = [
  { label: "Sessions", hash: HASH.inbox },
  { label: "Watch", hash: HASH.watch },
];

/** The Backlog's tabs (#750): what to pick up, and each feature as a tree. */
export const BACKLOG_TABS: Tab[] = [
  { label: "Board", hash: HASH.backlog },
  { label: "Features", hash: HASH.features },
];

export const MEMORY_TABS: Tab[] = [
  { label: "Decisions", hash: HASH.memory, warm: DESTS.memory.warm },
  { label: "Check-up", hash: HASH.checkUp, warm: () => prefetch("decision-cards", () => decisionCards()) },
  { label: "Skills", hash: HASH.skills, warm: DESTS.memory.warm },
  { label: "Policies", hash: HASH.policies, warm: DESTS.memory.warm },
  { label: "Your habits", hash: HASH.habits, warm: DESTS.memory.warm },
  { label: "Wiki", hash: HASH.wiki },
  { label: "Docs", hash: HASH.docs, warm: () => prefetch("docs", allDocs) },
  { label: "Lessons", hash: HASH.lessons, warm: DESTS.memory.warm },
];

export const HISTORY_TABS: Tab[] = [
  { label: "Timeline", hash: HASH.history, warm: DESTS.history.warm },
  { label: "Supervisor", hash: HASH.supervisor, warm: () => prefetch("supervisor-log", supervisorLog) },
  { label: "Reports", hash: HASH.reports },
];

/** Every page, for the command palette. */
export const PAGES = [
  { label: "Home", hash: HASH.inbox },
  { label: "Home: Watch", hash: HASH.watch },
  { label: "Flow", hash: HASH.flow },
  { label: "Backlog", hash: HASH.backlog },
  { label: "Backlog: Features", hash: HASH.features },
  { label: "Chat", hash: HASH.chat },
  { label: "Jobs", hash: HASH.jobs },
  { label: "Jobs: New job", hash: HASH.newJob },
  ...MEMORY_TABS.map((t) => ({ label: t.label === "Decisions" ? "Memory" : `Memory: ${t.label}`, hash: t.hash })),
  ...HISTORY_TABS.map((t) => ({ label: t.label === "Timeline" ? "History" : `History: ${t.label}`, hash: t.hash })),
  { label: "History: Search", hash: HASH.search },
  { label: "Settings", hash: HASH.settings },
  { label: "Settings: Connections", hash: HASH.connections },
];

/** The rail's one badge: everything waiting on you, on the Inbox (#251). Nothing
 * else gets a count of its own. */
function useBadges(): Partial<Record<NavKey, number>> {
  return { inbox: useNeedsCount() };
}

function go(d: Dest) {
  if (location.hash !== d.hash && !(d.hash === "#/" && (location.hash === "" || location.hash === "#"))) {
    location.hash = d.hash;
  }
}

function NavButton({ d, at, badge, className, onPick }: {
  d: Dest;
  at: NavKey | null;
  badge?: number;
  className: string;
  /** Also told of a press, on the page you're on too. */
  onPick?: () => void;
}) {
  const Icon = d.icon;
  const here = at === d.key;
  return (
    <button
      className={className}
      aria-current={here ? "page" : undefined}
      aria-label={badge ? `${d.label}, ${badge}` : d.label}
      title={d.label}
      onPointerEnter={d.warm}
      onPointerDown={d.warm}
      onClick={() => {
        onPick?.();
        go(d);
      }}
    >
      <span className="nav-icon">
        <Icon />
        {!!badge && <span className={`nav-badge${d.key === "inbox" ? " needs" : ""}`}>{badge > 99 ? "99+" : badge}</span>}
      </span>
      <span className="nav-label">{d.label}</span>
    </button>
  );
}

/** The desktop's rail: the seven sections, New at the top, Settings at the foot.
 * New opens the one composer: in Chat its place is Chat (#452). */
export function Rail({ at }: { at: NavKey | null }) {
  const badges = useBadges();
  const chat = at === "chat";
  const label = chat ? "New chat" : "New session";
  return (
    <nav className="rail" aria-label="Sections">
      <button
        className="rail-new"
        aria-label={label}
        title={label}
        onClick={() => {
          if (!chat) location.hash = "#/new";
          else if (location.hash !== HASH.chat) location.hash = HASH.chat;
          focusComposer();
        }}
      >
        <Plus />
      </button>
      {SECTIONS.map((k) => (
        <NavButton key={k} d={DESTS[k]} at={at} badge={badges[k]} className="rail-item" />
      ))}
      <div className="rail-gap" />
      <HostButton />
      <NavButton d={DESTS.settings} at={at} className="rail-item" />
    </nav>
  );
}

/** The phone's tab bar: four sections, and More for the others and Settings (#806). */
export function TabBar({ at }: { at: NavKey | null }) {
  const badges = useBadges();
  return (
    <nav className="tabbar" aria-label="Sections">
      {BAR.map((k) => (
        <NavButton key={k} d={DESTS[k]} at={at} badge={badges[k]} className="tab" />
      ))}
      <More at={at} />
    </nav>
  );
}

/** The tab bar's last button, and the menu it opens above the bar. Its entries are
 * pages, so it's a list of buttons that More expands, not an ARIA menu of commands.
 * No badge: what waits on you is counted on Home. */
function More({ at }: { at: NavKey | null }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  // Opened from the keyboard, the first entry takes it.
  const byKey = useRef(false);

  useLayoutEffect(() => {
    if (open && byKey.current) list.current?.querySelector("button")?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    // Only a move since it opened: the event of the one before can come late.
    const from = location.hash;
    const onMove = () => {
      if (location.hash !== from) setOpen(false);
    };
    // Before the page's own Esc, which would leave the page too.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      button.current?.focus();
      setOpen(false);
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("hashchange", onMove);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("hashchange", onMove);
    };
  }, [open]);

  const onKeyDown = (e: ReactKeyboardEvent) => {
    if (!open) return;
    // The page's plain keys wait while the menu has the keyboard.
    e.stopPropagation();
    const all = [...list.current!.querySelectorAll("button")];
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: i + 1, ArrowUp: i < 0 ? -1 : i - 1, Home: 0, End: -1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    all.at(to % all.length)!.focus();
  };

  return (
    <div
      className="tab-more"
      onKeyDown={onKeyDown}
      onBlur={(e) => {
        // Tabbed out of it. A tap outside is the scrim's.
        if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) setOpen(false);
      }}
    >
      {open && <div className="scrim" onClick={() => setOpen(false)} />}
      <button
        ref={button}
        className="tab"
        aria-current={at && MORE.includes(at) ? "true" : undefined}
        aria-expanded={open}
        aria-controls={open ? "more-menu" : undefined}
        onClick={(e) => {
          byKey.current = e.detail === 0;
          setOpen(!open);
        }}
      >
        <span className="nav-icon">
          <Dots />
        </span>
        <span className="nav-label">More</span>
      </button>
      {open && (
        <ul ref={list} id="more-menu" className="menu more-menu" aria-label="More">
          {MORE.map((k) => (
            <li key={k}>
              <NavButton
                d={DESTS[k]}
                at={at}
                className="more-item"
                onPick={() => {
                  button.current?.focus();
                  setOpen(false);
                }}
              />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Keeps the current tab in sight in a row too narrow for them all (#673), and
 * says which ends are cut (`data-cut`), for the fade that hints at more. Moves
 * only the row: scrollIntoView could scroll the page too. */
function useTabInSight(current?: string) {
  const row = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const nav = row.current;
    if (!nav) return;
    const mark = () => {
      const left = nav.scrollLeft > 1;
      const right = nav.scrollLeft + nav.clientWidth < nav.scrollWidth - 1;
      if (left || right) nav.dataset.cut = left && right ? "both" : left ? "left" : "right";
      else delete nav.dataset.cut;
    };
    const center = () => {
      const on = nav.querySelector('[aria-current="page"]');
      if (on) {
        const [a, b] = [nav.getBoundingClientRect(), on.getBoundingClientRect()];
        nav.scrollLeft += b.left + b.width / 2 - (a.left + a.width / 2);
      }
      mark();
    };
    center();
    nav.addEventListener("scroll", mark, { passive: true });
    // A turned phone, a font that lands late or a new count moves the tabs.
    const sizes = new ResizeObserver(center);
    for (const el of [nav, ...nav.children]) sizes.observe(el);
    return () => {
      nav.removeEventListener("scroll", mark);
      sizes.disconnect();
    };
  }, [current]);
  return row;
}

/**
 * The pages inside a section, as tabs under its top bar. `counts` puts a number
 * on a tab (unread docs), never a badge on the nav.
 */
export function SectionTabs({
  tabs,
  label,
  counts,
  at,
}: {
  tabs: Tab[];
  label: string;
  counts?: Record<string, number>;
  /** The tab that's current, when the address alone doesn't say: the Inbox beside an open session. */
  at?: string;
}) {
  const here = at ?? (location.hash || "#/");
  // The longest tab the address is in: `#/memory/docs/12` is Docs, not Decisions.
  const current = tabs
    .filter((t) => here === t.hash || here.startsWith(`${t.hash}/`))
    .sort((a, b) => b.hash.length - a.hash.length)[0];
  const row = useTabInSight(current?.hash);
  // The bar stays put and opaque while the row in it scrolls and fades at its ends.
  return (
    <div className="section-bar">
      <nav ref={row} className="section-tabs" aria-label={label}>
        {tabs.map((t) => {
          const on = t === current;
          const n = counts?.[t.label];
          return (
            <a
              key={t.hash}
              href={t.hash}
              className={`section-tab ${on ? "on" : ""}`}
              aria-current={on ? "page" : undefined}
              onPointerEnter={t.warm}
              onPointerDown={t.warm}
              onClick={(e) => {
                // The section's page already; no history entry for staying put.
                if (on && (location.hash || "#/") === t.hash) e.preventDefault();
              }}
            >
              {t.label}
              {!!n && <span className="count">{n}</span>}
            </a>
          );
        })}
      </nav>
    </div>
  );
}

/** Memory's tabs (#253): Decisions, Skills, Policies, Your habits, Notes, Wiki, Docs. */
export function MemoryTabs() {
  // Docs agents wrote since you last looked: a count on the tab.
  const unread = useApp((s) => s.unreadDocs);
  return <SectionTabs tabs={MEMORY_TABS} label="Memory" counts={{ Docs: unread }} />;
}

/** Home's tabs (#750), `at` the one on screen: beside an open session the address
 * is the session's. Watch counts the sessions on it. */
export function HomeTabs({ at }: { at: string }) {
  // Every connected host's (#507): a host that drops has its list emptied.
  const watched = useApp((s) => watchedNow(s).length);
  return <SectionTabs tabs={HOME_TABS} label="Home" counts={{ Watch: watched }} at={at} />;
}

/** The Backlog's tabs (#750), `at` the one on screen: beside the board the address
 * is the open item's. `features` is how many are unfinished. */
export function BacklogTabs({ features, at }: { features: number; at: string }) {
  return <SectionTabs tabs={BACKLOG_TABS} label="Backlog" counts={{ Features: features }} at={at} />;
}

/** History's tabs: the timeline (#254) and what the supervisor watches. */
export function HistoryTabs() {
  return <SectionTabs tabs={HISTORY_TABS} label="History" />;
}
