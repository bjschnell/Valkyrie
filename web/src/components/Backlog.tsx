import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type HTMLAttributes, type ReactNode } from "react";
import { standing } from "../lib/stand";
import { editPatch } from "../lib/optimistic";
import { GROUPS, allFeatures, chainLine, firstToStart, headingSays, isSplit, lane as laneOf, refFrom, splitNext, waitingOn, acceptTag, agentFiled, base, boardStep, byGroup, firstLane, cardActions, itemRef, rowState, tree, editChange, factsLine, inRepo, kindCounts, kindFilter, kept, launchModel, itemNo, liveSession, MODEL_CHOICES, noteOrigin, ofKind, prLink, priority, repoChoices, featureFinished, featureNext, featureOf, featureProgress, startAgent, startModel, type BriefAgent, type Group, type KindFilter, type Lane, type RepoFilter } from "../lib/backlog";
import { formOf, intentChange, isChange, type IntentForm } from "../lib/intent";
import { finds, landing, named, namedFirst } from "../lib/backlogSearch";
import { dropAt, movable } from "../lib/place";
import { useReorder } from "../lib/useReorder";
import { age } from "../lib/time";
import { ITEM_KINDS, PRIORITIES, type Item, type ItemFacts, type ItemKind, type Priority, type SessionInfo } from "../proto";
import {
  addItem,
  bootOn,
  changeItem,
  checkMerged,
  editItem,
  flagOn,
  itemFacts,
  itemsOn,
  launchItem,
  noteItem,
  placeItem,
  removeItem,
  sendFile,
  sessionsOn,
  setStatus,
  setStatuses,
  shipMerged,
  takeFailedEdit,
  toast,
  useApp,
} from "../store";
import { HostGate, HostPicker, usePicked } from "./HostPicker";
import { HOME, sessionHash } from "../lib/fleet";
import { fitText } from "../lib/fitText";
import { itemHash } from "../lib/routes";
import { RepoSelect } from "./Repos";
import { Back, Chevron, Clip, Grip, Search } from "./icons";
import { BacklogTabs } from "./Nav";
import { Markdown } from "./Markdown";
import { Loading } from "./bits";
import { EmptyState } from "./states";
import { useDesktop, useMedia } from "./Terminal";
import { MicButton } from "./Mic";
import { FeatureReviews } from "./Reviews";
import { IntentFields, useIntent } from "./Intent";
import { comesWith, draftParent, draftPieces, heldSays, thin } from "../lib/refine";
import { goRefine, RefineButton } from "./Refine";
import { mockupWaits } from "../lib/mockup";
import { Meant } from "./Meant";
import { useMockup } from "./Mockup";
import { Whose } from "./Whose";
import { WorkSteps } from "./WorkSteps";
import { usePageKeys } from "../lib/pageKeys";
import { stands } from "../lib/flow";
import { featureHash, HASH } from "../lib/routes";

type Agent = BriefAgent;
const AGENT_KEY = "valk.backlog.agent";
const FOLDER_KEY = "valk.backlog.folder";
const DRAFT_KEY = "valk.backlog.draft";
/** The repository the board shows, `""` for no folder; absent for every one. */
const REPO_KEY = "valk.backlog.repo";
/** The one kind of item the board shows; absent for every kind. A new item
 * starts as that kind too. */
const KIND_KEY = "valk.backlog.kind";
/** The picker's value for every repository: no project path is relative. */
const ALL = "*";

const read = (key: string) => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};
const write = (key: string, value: string | null) => {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    /* kept for this visit only */
  }
};

/** Room for the four lanes side by side; narrower, one lane at a time (#266). */
export const LANES_SIDE = "(min-width: 900px)";
/** How many of Done the board shows until asked for more, and at most. */
const DONE_FEW = 5;
const DONE_MOST = 30;

/** The one repository the Backlog and Flow show, kept between visits. */
export function useRepoFilter(all: Item[]) {
  const choices = repoChoices(all);
  const [picked, setPicked] = useState<RepoFilter>(() => read(REPO_KEY));
  // A repository whose items are all gone shows every one rather than an empty page.
  const repo = picked !== null && choices.some((c) => c.repo === picked) ? picked : null;
  return {
    choices,
    repo,
    pick: (r: RepoFilter) => {
      setPicked(r);
      write(REPO_KEY, r);
    },
    /** Every repository for now, without keeping that choice. */
    showAll: () => setPicked(null),
  };
}

/** More repositories than this are a menu, since their chips would wrap (#690). */
const CHIPS_MOST = 4;

/** Picks the repository, when there's more than one to pick from: chips for a few,
 * a menu for more. */
export function RepoPicker({ choices, repo, pick }: { choices: ReturnType<typeof repoChoices>; repo: RepoFilter; pick: (r: RepoFilter) => void }) {
  if (choices.length < 2 && repo === null) return null;
  // "No folder" (an empty path) is a choice, not a repository.
  if (choices.filter((c) => c.repo).length > CHIPS_MOST)
    return (
      <select
        className="repo-menu"
        aria-label="Repository"
        value={repo ?? ALL}
        onChange={(e) => pick(e.target.value === ALL ? null : e.target.value)}
      >
        <option value={ALL}>All repos</option>
        {choices.map((c) => (
          <option key={c.repo} value={c.repo}>
            {c.label}
          </option>
        ))}
      </select>
    );
  return (
    <div className="seg" role="radiogroup" aria-label="Repository">
      <button role="radio" aria-checked={repo === null} className={`seg-item ${repo === null ? "on" : ""}`} onClick={() => pick(null)}>
        All
      </button>
      {choices.map((c) => (
        <button
          key={c.repo}
          role="radio"
          aria-checked={repo === c.repo}
          className={`seg-item ${repo === c.repo ? "on" : ""}`}
          title={c.repo || undefined}
          onClick={() => pick(c.repo)}
        >
          {c.label}
        </button>
      ))}
    </div>
  );
}

/** What the board is searched for, kept while an item is open to edit (the board is
 * drawn anew beside it) and gone once you leave the Backlog. */
let lastQuery = "";

const back = () => (history.length > 1 ? history.back() : (location.hash = HASH.backlog));

const itemSlot = (id: number) => document.querySelector<HTMLElement>(`.item-slot[data-item="${id}"]`);

/** What's open beside the board: an item to read or, with `edit`, its form; no `id`
 * for writing a new one down. */
export interface Panel {
  id: number | null;
  host: string;
  edit: boolean;
}

/** Whether the item form open now has changes that aren't saved. */
let unsaved: (() => boolean) | null = null;
let warned = 0;

/** Whether the form may be left: at once with nothing to lose, else when asked again. */
function mayLeave(): boolean {
  if (!unsaved?.() || Date.now() - warned < 5000) return true;
  warned = Date.now();
  toast("Not saved yet. Do that again to drop your changes.");
  return false;
}

/**
 * The backlog (DESIGN §8.12): bugs, features and chores written down for later.
 * Each one starts an agent on itself in a worktree of its own, and its lane
 * follows that session; only the order within a lane is moved by hand (#579).
 */
export function Backlog({ panel }: { panel?: Panel | null } = {}) {
  // The picked host's backlog (#492); every card below acts on it.
  const host = usePicked();
  // With room beside the board an item opens there (#723), else under its row.
  const aside = panel !== undefined;
  const editing = !!panel && (panel.id === null || panel.edit);
  const reading = panel && !panel.edit && panel.host === host ? panel.id : null;
  const all = useApp((s) => itemsOn(s, host));
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const [showDone, setShowDone] = useState(false);
  const repos = useRepoFilter(all);
  const { repo, choices } = repos;
  const pick = (r: RepoFilter) => {
    setReady(null);
    repos.pick(r);
  };
  const [kind, setKind] = useState<KindFilter>(() => kindFilter(read(KIND_KEY)));
  const pickKind = (k: KindFilter) => {
    setKind(k);
    setReady(null);
    write(KIND_KEY, k);
  };
  // The search (#580) narrows what the repository and kind leave.
  const [query, setQuery] = useState(lastQuery);
  const searching = query.trim() !== "";
  const box = useRef<HTMLInputElement>(null);
  const search = (q: string) => {
    lastQuery = q;
    setQuery(q);
    setReady(null);
    setCur(null);
    setOpened(null);
  };
  useEffect(
    () => () => {
      if (!location.hash.startsWith(HASH.backlog)) lastQuery = "";
    },
    [],
  );
  // A proposal's toast opens its card (#194): one a filter hides shows every
  // repository, or every kind, instead, without keeping that choice. A search that
  // hides it is cleared.
  const focus = useApp((s) => s.focusItem);
  const focused = focus === null ? undefined : all.find((i) => i.id === focus);
  useEffect(() => {
    if (focus === null) return;
    if (!focused) useApp.setState({ focusItem: null });
    else {
      if (!inRepo(focused, repo)) repos.showAll();
      if (!ofKind(focused, kind)) setKind(null);
      if (!finds(query, focused)) search("");
    }
  }, [focus, focused, repo, kind, query]);
  const found = searching ? all.filter((i) => finds(query, i)) : all;
  const inThisRepo = found.filter((i) => inRepo(i, repo));
  const counts = kindCounts(inThisRepo);
  const items = inThisRepo.filter((i) => ofKind(i, kind));
  const { filed: waiting, groups } = byGroup(items, sessions, boot, all);
  // A draft's pieces are answered with it, not one by one (#732).
  const filed = waiting.filter((i) => !comesWith(i, all));
  const open = items.length - groups.done.length;
  // Only items with a branch can be found merged.
  const mergeable = items.some((i) => (i.status === "open" || agentFiled(i)) && i.branch && i.project);
  const [shipping, setShipping] = useState(false);
  // Two taps, as delete asks: the first finds what's merged and lists it, the second
  // ships exactly those, if they still are.
  const [ready, setReady] = useState<number[] | null>(null);
  useEffect(() => {
    if (!ready) return;
    const t = setTimeout(() => setReady(null), 8000);
    return () => clearTimeout(t);
  }, [ready]);
  const listed = ready?.map((id) => `#${itemNo(all, id)}`).join(" ");
  const shipLabel = shipping ? (ready ? "Shipping…" : "Checking…") : ready ? `Ship ${listed}` : "Ship merged";
  const ship = async () => {
    setShipping(true);
    try {
      if (ready) {
        await shipMerged(ready, host);
        setReady(null);
      } else {
        const merged = await checkMerged((id) => items.some((i) => i.id === id), host);
        if (merged.length) setReady(merged);
      }
    } finally {
      setShipping(false);
    }
  };

  // The board's lanes (#266), each a tree of rows; Done shows its newest few.
  const side = useMedia(LANES_SIDE);
  // Up next is what's ready, then what waits on another (#578).
  const next = splitNext(groups.next, all);
  const laneRows = GROUPS.map(({ group }) => {
    if (group === "next") return [...namedFirst(tree(next.ready), query), ...namedFirst(tree(next.waiting), query)];
    const rows = namedFirst(tree(groups[group]), query);
    return group === "done" ? rows.slice(0, showDone ? DONE_MOST : DONE_FEW) : rows;
  });
  // j/k move down and up a lane, h/l between lanes, Enter opens or closes a
  // card, Esc closes it. Lanes follow sessions (#15); < and > reorder within one.
  const [cur, setCur] = useState<[number, number] | null>(null);
  const [opened, setOpened] = useState<number | null>(null);
  const selected = cur ? (laneRows[cur[0]]?.[cur[1]]?.item.id ?? null) : null;
  // A phone shows one lane: the one picked, else the one with the item a search names,
  // else In progress or the first with cards. A lane is picked for the search it was
  // picked in, so a new one shows what it found.
  const [shown, setShown] = useState<{ group: Group; query: string } | null>(null);
  const namedAt = laneRows.findIndex((rows) => rows.some(({ item }) => named(query, item)));
  const laneAt =
    shown?.query === query ? GROUPS.findIndex(({ group }) => group === shown.group)
    : namedAt >= 0 ? namedAt
    : GROUPS.findIndex(({ group }) => group === firstLane(groups));
  const swipe = useRef<{ x: number; y: number } | null>(null);
  const showLane = (i: number) => {
    setShown({ group: GROUPS[Math.max(0, Math.min(GROUPS.length - 1, i))].group, query });
    setCur(null);
  };
  const move = (key: "j" | "k" | "h" | "l") => {
    // On a phone the cursor stays in the lane on show.
    const sizes = laneRows.map((rows, i) => (side || i === laneAt ? rows.length : 0));
    const at = boardStep(sizes, cur, key);
    pickAt(at);
    if (at && reading !== null) show(laneRows[at[0]][at[1]].item.id);
  };
  const pickAt = (at: [number, number] | null) => {
    setCur(at);
    if (!at) return;
    const id = laneRows[at[0]][at[1]].item.id;
    document.querySelector<HTMLElement>(`.item-slot[data-item="${id}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  // Reordering (#579): off while a search narrows the lanes and tops them with what
  // it names. A row with nowhere to go has no grip.
  const waits = new Set(next.waiting.map((r) => r.item.id));
  const amongOf = (li: number, id: number) => {
    const among = searching ? [] : movable(laneRows[li], id, (i) => waits.has(i.id));
    return among.length > 1 ? among : [];
  };
  // The cursor stays on the item it was on, whichever row that is now.
  const [follow, setFollow] = useState<number | null>(null);
  useLayoutEffect(() => {
    if (follow === null) return;
    const li = laneRows.findIndex((rows) => rows.some((r) => r.item.id === follow));
    pickAt(li < 0 ? null : [li, laneRows[li].findIndex((r) => r.item.id === follow)]);
    setFollow(null);
  }, [follow]);
  const drop = (id: number, to: number) => {
    const li = laneRows.findIndex((rows) => rows.some((r) => r.item.id === id));
    if (li < 0) return;
    // The top is the repository's, the kinds a filter hides included.
    const whole = byGroup(all.filter((i) => inRepo(i, repo)), sessions, boot, all).groups.next;
    const at = dropAt(amongOf(li, id), id, to, tree(splitNext(whole, all).ready)[0]?.item.id);
    if (!at) return;
    placeItem(id, at, host);
    if (selected !== null) setFollow(selected);
  };
  const { mark, grip } = useReorder(itemSlot, drop);
  const step = (id: number | null, by: 1 | -1) => {
    if (id === null) return;
    if (searching) return toast("Clear the search to reorder");
    const li = laneRows.findIndex((rows) => rows.some((r) => r.item.id === id));
    if (li >= 0) drop(id, amongOf(li, id).findIndex((r) => r.id === id) + by);
  };
  // Stepping through items is one place in the browser's history, not a trail.
  const show = (id: number) => {
    if (!mayLeave()) return;
    if (panel) location.replace(itemHash(id, host));
    else location.hash = itemHash(id, host);
  };
  const shut = () => location.replace(HASH.backlog);
  const toggle = (id: number) => {
    if (!aside) setOpened((was) => (was === id ? null : id));
    else if (reading === id) shut();
    else show(id);
  };
  // The cursor goes to the item that opened, however it did, once its row is there.
  const onBoard = reading !== null && laneRows.some((rows) => rows.some((r) => r.item.id === reading));
  useLayoutEffect(() => {
    if (onBoard && reading !== selected) setFollow(reading);
  }, [reading, onBoard]);
  // Another machine picked: the item open was this one's.
  const wasOn = useRef(host);
  useEffect(() => {
    if (wasOn.current !== host && reading === null && panel && !editing && panel.host === wasOn.current) shut();
    wasOn.current = host;
  }, [host]);
  const newItem = () => (location.hash = itemHash("new", host));
  // Another host's board isn't this one: a ship check found here doesn't carry over.
  useEffect(() => setReady(null), [host]);
  usePageKeys("backlog", {
    n: newItem,
    a: newItem,
    q: () => (location.hash = "#/"),
    j: () => move("j"),
    k: () => move("k"),
    h: () => move("h"),
    l: () => move("l"),
    "<": () => step(selected ?? opened ?? reading, -1),
    ">": () => step(selected ?? opened ?? reading, 1),
    Enter: () => selected !== null && toggle(selected),
    "/": () => box.current?.focus(),
    Escape: () => {
      // The panel first; the cursor stays where it was.
      if (reading !== null) return shut();
      if (opened === null && searching) return search("");
      setOpened(null);
      setCur(null);
    },
  }, { off: editing, blurOnEscape: aside });

  // On a phone it's in the filter row: the title bar has no room for it (#728).
  const shipButton = mergeable && (
    <button
      className={`ghost ${ready ? "item-sure" : ""}`}
      disabled={shipping}
      title="As of the last fetch; valk todo ship --merged fetches first"
      onClick={() => void ship()}
    >
      {shipLabel}
    </button>
  );

  const orderOf = (li: number, id: number) => {
    const among = amongOf(li, id);
    const nth = among.findIndex((r) => r.id === id);
    return {
      grip: nth < 0 ? undefined : grip(id, among),
      up: nth > 0 ? () => step(id, -1) : undefined,
      down: nth >= 0 && nth < among.length - 1 ? () => step(id, 1) : undefined,
    };
  };

  const unfinished = useMemo(() => allFeatures(all).filter((f) => inRepo(f.root, repo) && !featureFinished(f)).length, [all, repo]);
  const board = (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={() => (location.hash = "#/")}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Backlog</h1>
        </div>
        <HostPicker />
        {side && shipButton}
        {/* Beside an open item, that has the one primary. */}
        <button className={panel ? "ghost" : "primary"} title="Write something down (n)" onClick={newItem}>
          New item
        </button>
      </header>
      <BacklogTabs features={unfinished} at={HASH.backlog} />
      <main className={`inbox backlog ${side ? "backlog-lanes" : ""}`}>
        <HostGate host={host}>
        {all.length > 0 && (
          <div className="backlog-filter">
            <div className="backlog-search">
              <Search />
              <input
                ref={box}
                type="search"
                enterKeyHint="search"
                placeholder="Search"
                aria-label="Search the backlog by number, title, description, kind or repository"
                value={query}
                onChange={(e) => search(e.target.value)}
                onKeyDown={(e) => {
                  if (e.nativeEvent.isComposing) return;
                  if (e.key === "Enter") {
                    e.currentTarget.blur();
                    // On a phone, in the lane on show.
                    if (searching) pickAt(landing(laneRows.map((rows, i) => (side || i === laneAt ? rows : [])), query));
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    search("");
                    e.currentTarget.blur();
                  }
                }}
                spellCheck={false}
              />
              {!query && side && !editing && <kbd>/</kbd>}
            </div>
            <RepoPicker choices={choices} repo={repo} pick={pick} />
            <select aria-label="Kind" value={kind ?? ALL} onChange={(e) => pickKind(e.target.value === ALL ? null : (e.target.value as ItemKind))}>
              <option value={ALL}>Every kind</option>
              {ITEM_KINDS.map((k) => (
                <option key={k} value={k}>
                  {k[0].toUpperCase() + k.slice(1)} ({counts[k]})
                </option>
              ))}
            </select>
            {!side && shipButton}
          </div>
        )}
        {filed.length > 0 && <FiledTray items={filed} aside={aside} />}
        {searching && items.length === 0 && (
          <div className="calm backlog-calm" role="status">
            <div className="calm-title">
              Nothing matches “{query.trim()}”{found.length > 0 ? " here" : ""}
            </div>
            {found.length > 0 ? (
              <button
                className="ghost"
                onClick={() => {
                  repos.showAll();
                  setKind(null);
                }}
              >
                Show {found.length} in every {[repo !== null && "repository", kind !== null && "kind"].filter(Boolean).join(" and ")}
              </button>
            ) : (
              <button className="ghost" onClick={() => search("")}>
                Clear the search
              </button>
            )}
          </div>
        )}
        {!searching && open === 0 && kind !== null && (
          <div className="calm backlog-calm">
            <div className="calm-title">
              No open {kind} items{repo !== null ? " here" : ""}
            </div>
            <button className="ghost" onClick={() => pickKind(null)}>
              Show every kind
            </button>
          </div>
        )}
        {!searching && open === 0 && kind === null && repo !== null && (
          <div className="calm backlog-calm">
            <div className="calm-title">Nothing open here</div>
            <button className="ghost" onClick={() => pick(null)}>
              Show every repository
            </button>
          </div>
        )}
        {!searching && open === 0 && kind === null && repo === null && (
          <div className="calm backlog-calm">
            <div className="calm-title">Nothing written down</div>
            <div className="calm-sub">
              Note a bug or an idea when it comes to you, with a screenshot if you have one. When you're ready, one tap starts an
              agent on it in a worktree of its own.
            </div>
          </div>
        )}
        {items.length > 0 && !side && (
          <div className="seg lane-switch" role="tablist" aria-label="Lane">
            {GROUPS.map(({ group, short }, i) => (
              <button
                key={group}
                role="tab"
                aria-selected={i === laneAt}
                className={`seg-item ${i === laneAt ? "on" : ""}`}
                onClick={() => showLane(i)}
              >
                {short}
                {(group !== "done" || searching) && <span className="count">{groups[group].length}</span>}
              </button>
            ))}
          </div>
        )}
        {items.length > 0 && (
          <div
            className="lanes"
            onTouchStart={(e) => {
              const gripped = (e.target as Element).closest(".item-grip");
              swipe.current = gripped ? null : { x: e.touches[0].clientX, y: e.touches[0].clientY };
            }}
            onTouchEnd={(e) => {
              const from = swipe.current;
              swipe.current = null;
              if (side || !from) return;
              const dx = e.changedTouches[0].clientX - from.x;
              const dy = e.changedTouches[0].clientY - from.y;
              if (Math.abs(dx) > 60 && Math.abs(dx) > 2 * Math.abs(dy)) showLane(laneAt + (dx < 0 ? 1 : -1));
            }}
          >
            {GROUPS.map(({ group, title }, li) => {
              if (!side && li !== laneAt) return null;
              const list = groups[group];
              const more = Math.min(list.length, DONE_MOST) - DONE_FEW;
              return (
                <section key={group} className={`lane lane-${group}`} aria-label={title}>
                  {side && (
                    <h2 className="section-title lane-title">
                      {title} <span className="count">{list.length}</span>
                    </h2>
                  )}
                  <div className="list lane-list">
                    {laneRows[li].map(({ item, lane, depth }, ri) => (
                      <Fragment key={item.id}>
                        {group === "next" && next.waiting.length > 0 && ri === 0 && next.ready.length > 0 && (
                          <h3 className="lane-part">Ready, {next.ready.length}</h3>
                        )}
                        {group === "next" && next.waiting.length > 0 && ri === next.ready.length && (
                          <h3 className="lane-part">Waiting on another, {next.waiting.length}</h3>
                        )}
                        <ItemCard
                          item={item}
                          lane={lane}
                          depth={depth}
                          picked={cur !== null && cur[0] === li && cur[1] === ri}
                          open={!aside && opened === item.id}
                          current={aside ? reading === item.id : undefined}
                          onToggle={() => toggle(item.id)}
                          order={{ mark: mark(item.id), ...orderOf(li, item.id) }}
                        />
                      </Fragment>
                    ))}
                    {list.length === 0 && <div className="lane-empty">Nothing here</div>}
                  </div>
                  {group === "done" && more > 0 && (
                    <button className="ghost lane-more" onClick={() => setShowDone(!showDone)}>
                      {showDone ? "Show fewer" : `Show ${more} more`}
                    </button>
                  )}
                </section>
              );
            })}
          </div>
        )}
        {items.length > 0 && side && (
          <p className="lane-keys">
            <span>
              <kbd>j</kbd> <kbd>k</kbd> move in a lane
            </span>
            <span>
              <kbd>h</kbd> <kbd>l</kbd> next lane
            </span>
            <span>
              <kbd>&lt;</kbd> <kbd>&gt;</kbd> reorder
            </span>
            <span>
              <kbd>/</kbd> search
            </span>
            <span>
              <kbd>Enter</kbd> open
            </span>
            <span>
              <kbd>Esc</kbd> close
            </span>
            <span className="lane-keys-why">
              Lanes follow each item's session. The order within one is yours.
            </span>
          </p>
        )}
        </HostGate>
      </main>
    </div>
  );
  if (!aside) return board;
  // One tree with the panel open or not, so the board keeps its place.
  const key = panel && `${panel.id ?? "new"}@${panel.host}`;
  const readLane = laneRows.findIndex((rows) => rows.some((r) => r.item.id === reading));
  return (
    <div className="split split-side">
      {board}
      {panel && (
        <div className="split-pane">
          {editing || panel.id === null ? (
            <ItemEditor key={key} id={panel.id} host={panel.host} beside />
          ) : (
            <ItemReader key={key} id={panel.id} host={panel.host} order={readLane < 0 ? undefined : orderOf(readLane, panel.id)} onClose={shut} />
          )}
        </div>
      )}
    </div>
  );
}

/**
 * What agents filed that nobody has accepted or dropped (#252): one tray above the
 * list, every one ticked; Accept or Drop the ticked ones. On a phone it's one line
 * until opened. A proposal's toast, or Needs you's Filed row, opens it (#435).
 */
function FiledTray({ items, aside }: { items: Item[]; aside: boolean }) {
  const host = usePicked();
  const desktop = useDesktop();
  const focus = useApp((s) => s.focusItem);
  const [open, setOpen] = useState(desktop);
  const [skip, setSkip] = useState<Set<number>>(new Set());
  const ticked = items.filter((i) => !skip.has(i.id));
  const trayRef = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (focus === null || !items.some((i) => i.id === focus)) return;
    setOpen(true);
    trayRef.current?.scrollIntoView({ block: "nearest" });
    useApp.setState({ focusItem: null });
  }, [focus, items]);
  const answer = (status: "open" | "dropped") => {
    setStatuses(
      ticked.map((i) => i.id),
      status,
      host,
    );
    setSkip(new Set());
  };
  return (
    <section ref={trayRef} className="filed-tray" aria-label="To accept">
      <button className="filed-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="attn-mark attn-filed" aria-hidden />
        <span className="filed-title">{items.length} to accept</span>
        <span className="filed-sub">filed by agents: accept what's worth doing, drop the rest</span>
        <Chevron />
      </button>
      {open && (
        <>
          <ul className="filed-list">
            {items.map((i) => (
              <li key={i.id}>
                <label className="filed-row">
                  <input
                    type="checkbox"
                    checked={!skip.has(i.id)}
                    onChange={() =>
                      setSkip((was) => {
                        const next = new Set(was);
                        if (next.has(i.id)) next.delete(i.id);
                        else next.add(i.id);
                        return next;
                      })
                    }
                  />
                  <span className="item-ref">{itemRef(i)}</span>
                  <span className="filed-name">{i.title}</span>
                  <span className="tag">
                    {i.kind} · {i.by}
                  </span>
                </label>
                <button className="ghost filed-edit" aria-label={`Read or edit ${itemRef(i)}`} onClick={() => mayLeave() && (location.hash = itemHash(i.id, host, !aside && !i.intent_draft))}>
                  {aside || i.intent_draft ? "Open" : "Edit"}
                </button>
              </li>
            ))}
          </ul>
          <div className="order-actions">
            <button className="ghost" disabled={ticked.length === 0} onClick={() => answer("dropped")}>
              Drop {ticked.length}
            </button>
            <button className="ghost" disabled={ticked.length === 0} onClick={() => answer("open")}>
              Accept {ticked.length}
            </button>
          </div>
        </>
      )}
    </section>
  );
}

/**
 * Launching an item that waits on another asks once more (#578): the first tap says
 * what it would start before (`label`), a second within a few seconds starts it.
 * `waits` is empty for one that's ready, which never asks.
 */
function useEarly(waits: number[], item: Item, items: Item[], sessions: SessionInfo[], boot: number) {
  const [asked, setAsked] = useState(false);
  useEffect(() => {
    if (!asked) return;
    const t = setTimeout(() => setAsked(false), 5000);
    return () => clearTimeout(t);
  }, [asked]);
  const first = waits.length ? (firstToStart({ ...item, blocked_by: waits }, items, sessions, boot)?.item.id ?? waits[0]) : null;
  return {
    /** Whether this tap only asked: the caller starts nothing. */
    asks: () => {
      if (first === null || asked) return false;
      setAsked(true);
      return true;
    },
    label: asked && first !== null ? `Start before ${refFrom(item, first, items)}?` : null,
  };
}

/** Notes begun and not left yet, by item: closing it, or stepping past, keeps them. */
const noteDrafts = new Map<string, string>();

type Order = { grip?: HTMLAttributes<HTMLElement>; up?: () => void; down?: () => void };

/**
 * What an open item says and does, the same under its row and in the panel beside the
 * board (#723), which draws its text itself, above this, and has Edit in the header.
 */
function useItem({ item, lane, host, open, order, depth = 0, inTree = false, panel = false }: {
  item: Item;
  lane: Lane;
  host: string;
  open: boolean;
  order?: Order;
  depth?: number;
  inTree?: boolean;
  panel?: boolean;
}) {
  const now = useApp((s) => s.now);
  const items = useApp((s) => itemsOn(s, host));
  // Its feature (#408): how far it is, on its root; the root, on the rest.
  const feature = featureOf(items, item.id);
  const [done, of] = feature ? featureProgress(feature) : [0, 0];
  // Pieces only proposed are under the draft they came with (#732), not here too.
  const proposed = draftPieces(item, items);
  const onlyProposed = proposed.length > 0 && !!feature && feature.nodes.every((n) => n.item.id === item.id || proposed.includes(n.item));
  const up = item.parent == null ? undefined : items.find((i) => i.id === item.parent);
  // The feature it's part of, by name; a chain made with --after alone has none, and
  // says what starts it instead (#578).
  const group = !feature || onlyProposed || !isSplit(feature) || (depth > 0 && up) ? null : feature.root.id === item.id ? `${done}/${of} pieces done` : `${feature.root.title} · ${done}/${of}`;
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const [busy, setBusy] = useState(false);
  const [agent, setAgent] = useState<Agent>(() => startAgent(item, read(AGENT_KEY)));
  // Edited text, or null while the field follows the agent: its last model on the item.
  const [typed, setTyped] = useState<string | null>(null);
  const model = typed ?? startModel(item, agent);
  const live = liveSession(item, sessions, boot);
  // The supervisor's flag on its session: a red or conflicting PR.
  const flag = useApp((s) => (live ? flagOn(s, host, live.id) : undefined));
  const at = stands(item, items, sessions, boot, new Map(live && flag ? [[live.id, flag]] : []));
  const where = rowState(item, lane, items, at, (id) => refFrom(item, id, items));
  const says = inTree ? null : chainLine(item, lane, items, sessions, boot);
  // Why it doesn't start by itself (#732): being refined, or its draft waits.
  const held = lane === "backlog" ? heldSays(item) : null;
  const chain = [says, held].filter(Boolean).join(" · ") || null;
  // A piece proposed with its item's draft: answered there, all of them at once.
  const settledBy = draftParent(item, items);
  // Accept, Open, Launch: Launch beside Open while only takes are live (it hands
  // the item over), Accept beside it for an agent's own filed work.
  const actions = cardActions(item, sessions, boot);
  const pr = prLink(item.pr ?? undefined);

  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await f();
    } finally {
      setBusy(false);
    }
  };
  const early = useEarly(lane === "backlog" ? waitingOn(item, items) : [], item, items, sessions, boot);
  const launch = () =>
    early.asks() ||
    act(async () => {
      try {
        write(AGENT_KEY, agent);
        const id = await launchItem(item.id, agent, true, typed === null ? undefined : launchModel(typed) ?? "", host);
        navigator.vibrate?.(10);
        location.hash = sessionHash(id, host);
      } catch (e) {
        toast(`Couldn't start: ${(e as Error).message}`);
      }
    });
  // Shown at once with Undo in the toast; the daemon hears when the Undo is gone.
  const status = (s: Item["status"]) => setStatus(item.id, s, host);
  const remove = () => removeItem(item.id, host);
  // Back to the backlog stops the agent on it, so with one running it asks twice too.
  const [back, setBack] = useState(false);
  useEffect(() => {
    if (!back) return;
    const t = setTimeout(() => setBack(false), 5000);
    return () => clearTimeout(t);
  }, [back]);
  const startedBefore = (item.sessions?.length ?? 0) > 0 && !item.pr;
  const sendBack = () => (live && !back ? setBack(true) : act(() => changeItem(item.id, { do: "return" }, host)));

  // What its checkout holds, read from git when the card opens and as it changes.
  const [facts, setFacts] = useState<ItemFacts | null>(null);
  useEffect(() => {
    if (!open || !item.checkout) return setFacts(null);
    let stale = false;
    itemFacts(item.id, host).then(
      (f) => stale || setFacts(f),
      () => stale || setFacts(null),
    );
    return () => {
      stale = true;
    };
  }, [open, item.id, item.checkout, item.updated]);
  const [draft, setDraftNow] = useState(() => noteDrafts.get(`${item.id}@${host}`) ?? "");
  const setDraft = (text: string) => {
    noteDrafts.set(`${item.id}@${host}`, text);
    setDraftNow(text);
  };
  const leave = () =>
    act(async () => {
      if (await noteItem(item.id, draft, host)) setDraft("");
    });
  const who = (by: string) => (by === "human" ? "you" : by);
  const intent = useIntent(item, host);
  const mockup = useMockup(item, host);
  // With a draft intent on it too, which of the two this accepts (#731).
  const acceptWord = item.intent_draft ? "Accept item" : "Accept";

  const details = (
    <>
      {feature && !onlyProposed && !inTree && (
        <div className="item-feature">
          <div className="item-feature-head">
            Feature {done}/{of} done
            {(() => {
              const n = featureNext(feature, items);
              return n ? ` · next #${n.number}` : "";
            })()}{" "}
            · <a href={featureHash(item.id)}>see it in Features</a>
          </div>
          <ul className="item-pieces">
            {feature.nodes.map(({ item: p, depth: d }) => (
              <li
                key={p.id}
                style={{ paddingLeft: `${d}em` }}
                className={`${p.status === "shipped" || p.status === "dropped" ? "item-piece-done" : ""} ${p.id === item.id ? "item-piece-here" : ""}`}
              >
                #{p.number} {p.title} <span className="card-age">{p.id === item.id ? "this one" : p.status}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
      {agentFiled(item) && <div className="item-live">Filed and taken by {item.by}, not accepted yet</div>}
      {item.via_plan != null && (
        <div className="item-live">
          Accepted via plan (<a href={`${HASH.docs}/${item.via_plan}`}>doc {item.via_plan}</a>)
        </div>
      )}
      {live && (
        <div className="item-live">
          {lane === "needs" && <strong className="item-needs">Needs you</strong>}
          {live.name} · {standing(live).word}
        </div>
      )}
      {lane === "review" && !live && !pr && item.stopped && <div className="item-live">Stopped: {item.stopped}</div>}
      {lane === "review" && pr && (
        <div className="item-live">{item.pr_closed ? "PR closed without merging" : "PR open"}</div>
      )}
      {!onlyProposed && <FeatureReviews item={item} />}
      {item.parent != null && lane !== "done" && (
        <div className="item-whose">
          <Whose item={item} />
          <span className="muted">
            {kept(item) ? "Agents leave it to you. Its PR gets no separate review." : "Me: agents leave it to you, and its PR gets no separate review."}
          </span>
        </div>
      )}
      {order && (order.up || order.down || (item.place && lane !== "done")) && (
        <div className="item-order">
          {item.place && <span className="muted">Placed by you</span>}
          {item.place && (
            <button className="ghost" onClick={() => placeItem(item.id, { at: "priority" }, host)}>
              Back to priority order
            </button>
          )}
          {(order.up || order.down) && (
            <>
              <button className="ghost" disabled={!order.up} onClick={order.up}>
                Move up
              </button>
              <button className="ghost" disabled={!order.down} onClick={order.down}>
                Move down
              </button>
            </>
          )}
        </div>
      )}
      {(
        <>
          {!panel && item.body && item.body !== item.title && <p className="decision-body">{item.body}</p>}
          {!panel && <Meant key={item.id} item={item} host={host} />}
          {!panel && intent.section}
          {!panel && mockup.section}
          {!panel && mockup.dock}
          {thin(item) && lane === "backlog" && item.project && <p className="refine-hint">Short on detail? Refine has an agent say it back to you first.</p>}
          {settledBy && <p className="refine-hint">Accepted or discarded with the draft intent of <a href={itemHash(settledBy.id, host)}>{itemRef(settledBy)}</a>.</p>}
          {(item.attachments ?? []).map((a) => (
            <div key={a} className="item-file">
              <Clip /> {base(a)}
            </div>
          ))}
          <div className="decision-by">
            {item.by === "human" ? "written by you" : `written by ${item.by}`}
            {item.branch && <> · {item.branch}</>}
            {pr && (
              <>
                {" · "}
                <a href={pr} target="_blank" rel="noopener noreferrer">
                  pull request
                </a>
              </>
            )}
          </div>
          {facts && (
            <div className="item-facts">
              <div className="item-facts-line">{factsLine(facts)}</div>
              {facts.commits.map((c) => (
                <div key={c} className="item-commit">
                  {c}
                </div>
              ))}
            </div>
          )}
          {open && <WorkSteps item={item} host={host} />}
          {(item.notes ?? []).map((n, i) => (
            <div key={i} className="item-note">
              <div className="item-note-by">
                {who(n.by)} · {age(n.at * 1000, now)}
                {noteOrigin(n)}
              </div>
              <p>{n.text}</p>
            </div>
          ))}
          {lane !== "proposed" && (
            <form
              className="item-note-add"
              onSubmit={(e) => {
                e.preventDefault();
                if (draft.trim()) void leave();
              }}
            >
              <input
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                placeholder="Add a note for the next launch"
                aria-label="Add a note"
                maxLength={4000}
              />
              <button className="ghost" disabled={busy || !draft.trim()}>
                Note
              </button>
            </form>
          )}
        </>
      )}
    </>
  );
  // Where the item is read, a waiting mockup's answers are its buttons (#734); on the
  // board's card they're beside the pictures, and the card keeps its own.
  const buttons = intent.dock ?? (panel ? mockup.dock : null) ?? (
    <>
    {item.intent_draft && actions.includes("launch") && <p className="intent-say">{isChange(item.intent_draft) ? "The change to its intent" : "The draft intent"} isn't accepted, so the agent won't see it.</p>}
    <div className="card-actions">
      {!live && !settledBy && (
        <button className="ghost no" disabled={busy} onClick={remove}>
          Delete
        </button>
      )}
      {lane === "proposed" ? (
        <>
          {!panel && (
            <button className="ghost" disabled={busy} onClick={() => (location.hash = itemHash(item.id, host, true))}>
              Edit
            </button>
          )}
          {!settledBy && (
            <button className="primary" disabled={busy} onClick={() => void status("open")}>
              {acceptWord}
            </button>
          )}
        </>
      ) : lane === "done" ? (
        <button className="ghost" disabled={busy} onClick={() => void status("open")}>
          Reopen
        </button>
      ) : (
        <>
          <button className="ghost no" disabled={busy} onClick={() => void status("dropped")}>
            Drop
          </button>
          {startedBefore && (
            <button className={`ghost ${back ? "item-sure" : ""}`} disabled={busy} onClick={() => void sendBack()}>
              {back ? "Stop it and return" : "Back to backlog"}
            </button>
          )}
          {!panel && (
            <button className="ghost" disabled={busy} onClick={() => (location.hash = itemHash(item.id, host, true))}>
              Edit
            </button>
          )}
          {item.status === "open" && item.project && (lane === "backlog" || item.refining) && (
            <RefineButton item={item} agent={agent} model={typed === null ? undefined : (launchModel(typed) ?? "")} host={host} disabled={busy} />
          )}
          {lane === "review" && (
            <>
              {live && (
                <button className="ghost" onClick={() => (location.hash = sessionHash(live.id, host, true))}>
                  Review
                </button>
              )}
              <button className="ghost" disabled={busy} onClick={() => void status("shipped")}>
                Ship
              </button>
            </>
          )}
          {actions.map((a, i) => {
            const kind = i === actions.length - 1 ? "primary" : "ghost";
            if (a === "accept")
              return (
                <button key={a} className={kind} disabled={busy} onClick={() => void status("open")}>
                  {acceptWord}
                </button>
              );
            if (a === "open")
              return (
                <button key={a} className={kind} onClick={() => live && (location.hash = sessionHash(live.id, host))}>
                  Open
                </button>
              );
            if (a === "folder")
              return (
                <button key={a} className={kind} onClick={() => (location.hash = itemHash(item.id, host, true))}>
                  Pick a folder
                </button>
              );
            return (
              <span key={a} className="launch">
                <select
                  aria-label="Agent"
                  value={agent}
                  onChange={(e) => {
                    setAgent(e.target.value as Agent);
                    setTyped(null);
                  }}
                  disabled={busy}
                >
                  <option value="claude">Claude</option>
                  <option value="codex">Codex</option>
                  <option value="pi">Pi</option>
                  <option value="copilot">Copilot</option>
                </select>
                <input
                  aria-label="Model"
                  list={`models-${item.id}`}
                  value={model}
                  onChange={(e) => setTyped(e.target.value)}
                  placeholder="default"
                  disabled={busy}
                  autoCapitalize="none"
                  autoCorrect="off"
                  spellCheck={false}
                />
                <datalist id={`models-${item.id}`}>
                  {MODEL_CHOICES[agent].map((m) => (
                    <option key={m} value={m} />
                  ))}
                </datalist>
                <button className={kind} disabled={busy} onClick={() => void launch()}>
                  {busy ? "Starting…" : early.label ?? (lane === "review" ? "Relaunch" : "Launch")}
                </button>
              </span>
            );
          })}
        </>
      )}
    </div>
    </>
  );
  return { details, buttons, asks: (
      <>
        <Meant key={item.id} item={item} host={host} />
        {intent.section}
        {mockup.section}
      </>
    ), where, at, chain, group, now };
}

/**
 * An item in the list (#252): a row with its `api#2`, title, where it stands as a
 * dot and a word, and its tags; a piece sits one step in under its item. Opened,
 * the row's card has the rest and the answers. The Features tab (#484) draws the row
 * its own way (`face`) over the same card.
 */
export function ItemCard({
  item,
  lane,
  depth,
  picked,
  open,
  current,
  onToggle,
  face,
  order,
}: {
  face?: ReactNode;
  /** On the board, where it can be moved in its lane (#579): `up` and `down` one row,
   * absent at either end. */
  order?: Order & { mark: string };
  item: Item;
  lane: Lane;
  depth: number;
  picked: boolean;
  open: boolean;
  /** Where items open beside the board: whether this one is. */
  current?: boolean;
  onToggle: () => void;
}) {
  const inTree = face !== undefined;
  const host = usePicked();
  // Opened from a proposal's toast: this card, open and in view, once.
  const focused = useApp((s) => s.focusItem === item.id);
  const cardRef = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (!focused) return;
    if (!open && !current) onToggle();
    cardRef.current?.scrollIntoView({ block: "center" });
    useApp.setState({ focusItem: null });
  }, [focused]);
  const { details, buttons, where, at, chain, group, now } = useItem({ item, lane, host, open, order, depth, inTree });

  return (
    <div className={`item-slot ${picked ? "picked" : ""} ${order?.mark ?? ""} ${order?.grip ? "grippable" : ""}`} data-item={item.id} style={depth ? ({ "--depth": depth } as CSSProperties) : undefined}>
      {face ?? <button
        className={`row item-row ${picked ? "picked" : ""} ${current ? "current" : ""}`}
        aria-expanded={current === undefined ? open : undefined}
        aria-current={current || undefined}
        onClick={onToggle}
      >
        <span className="row-main">
          <span className="row-name">{item.title}</span>
          <span className="row-sub">
            {!headingSays(lane, where.word) && <span className={`state-tag state-text-${where.state}`}>{where.word}</span>}
            {acceptTag(item, where.word) && <span className="accept-tag">to accept</span>}
            <span className="tag item-meta">
              <span className="item-num">{itemRef(item)}</span>{kept(item) && " · yours"} · {item.kind}
              {lane !== "done" && (
                <>
                  {" · "}
                  <span className={priority(item) === "p1" ? "item-p1" : undefined}>{priority(item)}</span>
                </>
              )}
            </span>
          </span>
          {lane !== "done" && chain && <span className="row-chain">{chain}</span>}
          {lane !== "done" && group && <span className="row-chain">{group}</span>}
        </span>
        <span className="row-age">{age(item.updated * 1000, now)}</span>
      </button>}
      {/* For a pointer only: the keys and the card's buttons do the same. */}
      {order?.grip && (
        <span className="item-grip" aria-hidden title="Drag to reorder" {...order.grip}>
          <Grip />
        </span>
      )}
      {open && (
      <article ref={cardRef} className={`card item-card ${at ? `state-${where.state}` : ""} ${lane === "done" ? "item-done" : ""}`}>
        {details}
        {buttons}
      </article>
      )}
    </div>
  );
}

/**
 * An item beside the board (#723), to read first: what it says, its notes, and what
 * can be done with it at the foot. Edit turns the panel into its form.
 */
function ItemReader({ id, host, order, onClose }: { id: number; host: string; order?: Order; onClose: () => void }) {
  const items = useApp((s) => itemsOn(s, host));
  const item = items.find((i) => i.id === id);
  // Deleted, here or elsewhere: nothing to read any more.
  const had = useRef(false);
  useEffect(() => {
    if (item) had.current = true;
    else if (had.current) onClose();
  }, [item]);
  return (
    <div className="page item-reader">
      <header className="topbar">
        <div className="title">
          <h1 className="title-name">{item ? itemRef(item) : "Item"}</h1>
        </div>
        {item && (
          <button className="ghost" onClick={() => location.replace(itemHash(id, host, true))}>
            Edit
          </button>
        )}
        <button className="ghost" title="Close (Esc)" onClick={onClose}>
          Close
        </button>
      </header>
      <HostGate host={host}>
        {item ? (
          <ItemRead item={item} host={host} order={order} />
        ) : (
          <main className="launcher">{items.length === 0 || had.current ? <Loading /> : <EmptyState title="No such item" hint="It may have been deleted." />}</main>
        )}
      </HostGate>
    </div>
  );
}

/** An item's own page, where there's no board beside it: its form, or the item to read
 * when it carries an intent (#731), a mockup waits on it (#734) or nobody could reproduce
 * it (#735), which the form doesn't show. */
export function ItemPage({ id, host, edit }: { id: number | null; host: string; edit: boolean }) {
  const has = useApp((s) => itemsOn(s, host).some((i) => i.id === id && (i.intent || i.intent_draft || mockupWaits(i) || i.steps?.unreproduced)));
  // It stays to be read once its draft is discarded.
  const read = useRef(false);
  read.current = !edit && (read.current || has);
  return id !== null && read.current ? <ItemReader id={id} host={host} onClose={back} /> : <ItemEditor id={id} host={host} />;
}

function ItemRead({ item, host, order }: { item: Item; host: string; order?: Order }) {
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const items = useApp((s) => itemsOn(s, host));
  const lane = laneOf(item, sessions, boot, items);
  const { details, buttons, asks, where, chain, now } = useItem({ item, lane, host, open: true, order, panel: true });
  return (
    <>
      <main className={`launcher item-read state-${where.state}`}>
        <div>
          <h2 className="item-read-title">{item.title}</h2>
          <div className="row-sub">
            <span className={`state-tag state-text-${where.state}`}>{where.word}</span>
            <span className="tag">
              {item.kind} · {priority(item)} · {age(item.updated * 1000, now)}
              {kept(item) && " · yours"}
            </span>
          </div>
          {lane !== "done" && chain && <div className="row-chain">{chain}</div>}
        </div>
        {item.body && item.body !== item.title && <Markdown text={item.body} />}
        {asks}
        <div>{details}</div>
      </main>
      <footer className="dock item-read-dock">{buttons}</footer>
    </>
  );
}

interface Attachment {
  key: number;
  name: string;
  path: string | null;
}
let attachmentKey = 0;

/**
 * Writing an item down (`id` absent) or changing one. A new item is one box, the
 * first line its title, so a thought dictated on a phone goes in as it comes.
 */
const idList = (ids: number[] | undefined, items: Item[]) => (ids ?? []).map((i) => `#${itemNo(items, i)}`).join(", ");

/** "#12, 14" as the ids of items 12 and 14 of the repository `folder` (empty for none);
 * null if something in it isn't an item there. */
function parseIds(text: string, items: Item[], folder: string): number[] | null {
  const parts = text.split(/[\s,]+/).filter(Boolean);
  const ids = parts.map((p) =>
    /^#?\d+$/.test(p) ? items.find((i) => (i.project ?? "") === folder && i.number === Number(p.replace("#", "")))?.id : undefined,
  );
  return ids.some((n) => n === undefined) ? null : (ids as number[]);
}

/** `beside`: in the panel by the board, where an item goes back to being read (#723). */
export function ItemEditor({ id, host, beside = false }: { id: number | null; host: string; beside?: boolean }) {
  // The host its address names (#492), whatever the picker shows.
  const items = useApp((s) => itemsOn(s, host));
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const item = id === null ? null : (items.find((i) => i.id === id) ?? null);
  // Back from a refused save: the editor opens with that edit in it.
  const [retry] = useState(() => (id === null ? null : takeFailedEdit(id, host)));
  const start = item && retry ? { ...item, ...editPatch(retry) } : item;
  // An agent already on it: saving shouldn't start a second one.
  const running = item !== null && liveSession(item, sessions, boot) !== null;
  // A new one starts as the kind the board shows.
  const [kind, setKind] = useState<ItemKind>(start?.kind ?? kindFilter(read(KIND_KEY)) ?? "bug");
  const [prio, setPrio] = useState<Priority>(start ? priority(start) : "p2");
  // What it comes after, as typed: "#12, 14".
  const [after, setAfter] = useState(() => idList(start?.blocked_by, items));
  // The item it's a piece of, as typed: "#7", or empty for none.
  const [partOf, setPartOf] = useState(() => idList(start?.parent ? [start.parent] : [], items));
  const [title, setTitle] = useState(start?.title ?? "");
  const [text, setText] = useState(() => start?.body ?? (id === null ? (read(DRAFT_KEY) ?? "") : ""));
  const [folder, setFolder] = useState<string>(
    // A new item goes where the board is filtered to, else where the last one went.
    () => start?.project ?? (id === null ? read(REPO_KEY) || (read(FOLDER_KEY) ?? "") : ""),
  );
  const [files, setFiles] = useState<Attachment[]>([]);
  // An intent for an item without one (#731); its card edits one it has.
  const [intent, setIntent] = useState<IntentForm | null>(null);
  const intends = intent && intentChange(intent, null, null);
  const [busy, setBusy] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  // The item as the editor opened it, to send only what was changed here.
  const loaded = useRef<Item | null>(item);

  // An edit opened before the items arrived fills in once they do.
  useEffect(() => {
    if (!item || loaded.current) return;
    loaded.current = item;
    setKind(item.kind);
    setPrio(priority(item));
    setAfter(idList(item.blocked_by, items));
    setPartOf(idList(item.parent ? [item.parent] : [], items));
    setTitle(item.title);
    setText(item.body);
    setFolder(item.project ?? "");
  }, [item]);

  useEffect(() => {
    if (id === null) write(DRAFT_KEY, text || null);
  }, [id, text]);

  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    fitText(el, 320, 120);
  }, [text]);

  const attach = (picked: Iterable<File>) => {
    for (const file of picked) {
      const key = ++attachmentKey;
      setFiles((fs) => [...fs, { key, name: file.name || "image.png", path: null }]);
      sendFile(file, host).then(
        (path) => setFiles((fs) => fs.map((f) => (f.key === key ? { ...f, path } : f))),
        (e: Error) => {
          setFiles((fs) => fs.filter((f) => f.key !== key));
          toast(`${file.name}: ${e.message}`);
        },
      );
    }
  };

  const sending = files.some((f) => f.path === null);
  const ready = files.flatMap((f) => (f.path ? [f.path] : []));
  const empty = id === null ? !text.trim() : !title.trim();

  // As the board's Launch: one that would wait, by what's typed here, asks once more.
  const fresh = item === null || laneOf(item, sessions, boot, items) === "backlog";
  const typedAfter = { id: id ?? 0, number: 0, project: folder || null, blocked_by: parseIds(after, items, folder) ?? [] } as unknown as Item;
  const early = useEarly(fresh ? waitingOn(typedAfter, items) : [], typedAfter, items, sessions, boot);

  const typed = { title, body: text, kind, project: folder || null, priority: prio };
  // Beside the board a click or Esc can leave the form: with changes in it, that's asked.
  const dirty = useRef((): boolean => false);
  dirty.current = () => {
    if (id === null || !loaded.current || busy) return false;
    const [blocked_by, up] = [parseIds(after, items, folder), parseIds(partOf, items, folder)];
    return !!intends || !blocked_by || !up || editChange(loaded.current, loaded.current, { ...typed, blocked_by, parent: up[0] ?? 0 }) !== null;
  };
  const toReading = () => mayLeave() && location.replace(itemHash(id!, host));
  useEffect(() => {
    if (!beside || id === null) return;
    warned = 0;
    unsaved = () => dirty.current();
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.isComposing || e.defaultPrevented || document.querySelector("dialog[open]")) return;
      e.preventDefault();
      toReading();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      unsaved = null;
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  const save = async (then: "launch" | "refine" | null) => {
    const andLaunch = then === "launch";
    if (busy || sending || empty) return;
    const blocked_by = parseIds(after, items, folder);
    if (!blocked_by) return toast("Comes after: item numbers in this repository, like #12, 14");
    const up = parseIds(partOf, items, folder);
    if (!up || up.length > 1) return toast("Piece of: one item number in this repository, like #7");
    const parent = up[0] ?? 0;
    if (andLaunch && early.asks()) return;
    setBusy(true);
    try {
      let saved = id;
      if (id === null) {
        saved = await addItem({ title: "", body: text, kind, cwd: folder || null, attachments: ready, priority: prio, blocked_by, parent: parent || undefined }, host);
        write(DRAFT_KEY, null);
        write(FOLDER_KEY, folder || null);
      } else {
        const change = editChange(loaded.current, item, { ...typed, blocked_by, parent });
        if (change && "clash" in change) {
          // Seen now: saving again replaces the other change with this one.
          loaded.current = change.was;
          toast(change.clash);
          return;
        }
        if (intends && !(await changeItem(id, intends, host))) return;
        setIntent(null);
        if (change && then && !(await changeItem(id, change, host))) return;
        // Saved alone, it shows at once with Undo, and the daemon hears when that's gone.
        if (change && !then && change.do === "edit") editItem(id, change, host);
      }
      navigator.vibrate?.(10);
      if (andLaunch && saved !== null) {
        const session = await launchItem(saved, startAgent(item, read(AGENT_KEY)), true, undefined, host);
        location.replace(sessionHash(session, host));
      } else {
        // It's filed whatever becomes of refining it.
        if (then === "refine" && saved !== null && (await goRefine(saved, startAgent(item, read(AGENT_KEY)), undefined, host, (hash) => void location.replace(hash)))) return;
        location.replace(beside && id !== null ? itemHash(id, host) : HASH.backlog);
      }
    } catch (e) {
      toast((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="page launcher-page"
      onKeyDown={(e) => {
        if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
          e.preventDefault();
          void save(null);
        }
      }}
    >
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={beside && id !== null ? toReading : back}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">{id === null ? "Write it down" : `Edit #${item?.number ?? id}`}</h1>
          {host !== HOME && <div className="title-sub">on {host}</div>}
        </div>
      </header>

      <HostGate host={host}>
      <main className="launcher">
        <div className="seg" role="radiogroup" aria-label="Kind">
          {ITEM_KINDS.map((k) => (
            <button
              key={k}
              role="radio"
              aria-checked={kind === k}
              className={`seg-item ${kind === k ? "on" : ""}`}
              onClick={() => setKind(k)}
            >
              {k}
            </button>
          ))}
        </div>

        <div className="seg" role="radiogroup" aria-label="Priority">
          {PRIORITIES.map((p) => (
            <button
              key={p}
              role="radio"
              aria-checked={prio === p}
              className={`seg-item ${prio === p ? "on" : ""}`}
              onClick={() => setPrio(p)}
            >
              {p}
            </button>
          ))}
        </div>

        {id !== null && (
          <label className="field">
            <span className="field-label">Title</span>
            <input value={title} onChange={(e) => setTitle(e.target.value)} />
          </label>
        )}

        <label className="field">
          <span className="field-label">{id === null ? "What is it?" : "Details"}</span>
          <div
            className="field-row"
            onDragOver={(e) => {
              if (id === null && e.dataTransfer.types.includes("Files")) e.preventDefault();
            }}
            onDrop={(e) => {
              if (id !== null || !e.dataTransfer.files.length) return;
              e.preventDefault();
              attach(e.dataTransfer.files);
            }}
          >
            <textarea
              ref={area}
              rows={4}
              autoFocus={id === null}
              value={text}
              onChange={(e) => setText(e.target.value)}
              onPaste={(e) => {
                if (id !== null || !e.clipboardData.files.length) return;
                e.preventDefault();
                attach(e.clipboardData.files);
              }}
              placeholder={
                kind === "bug"
                  ? "What broke, and how to make it happen. The first line is the title."
                  : "The idea, as rough as it is. The first line is the title."
              }
            />
            <MicButton value={text} onChange={setText} />
          </div>
        </label>

        {intent ? (
          <IntentFields form={intent} onChange={setIntent} focus />
        ) : (
          item && !item.intent && !item.intent_draft && (item.status === "open" || item.status === "proposed") && (
            <button type="button" className="ghost intent-write" onClick={() => setIntent(formOf(null))}>
              Write an intent
            </button>
          )
        )}

        {id === null && (
          <div className="item-attach">
            <input
              ref={picker}
              type="file"
              accept="image/*,*/*"
              multiple
              hidden
              onChange={(e) => {
                if (e.target.files) attach(e.target.files);
                e.target.value = "";
              }}
            />
            <button type="button" className="ghost" onClick={() => picker.current?.click()}>
              <Clip /> Screenshot or file
            </button>
            {files.map((f) => (
              <span key={f.key} className={`attachment ${f.path ? "" : "sending"}`}>
                {f.path === null && <span className="spin" />}
                <span className="attachment-name">{f.name}</span>
                <button type="button" aria-label={`Remove ${f.name}`} onClick={() => setFiles((fs) => fs.filter((x) => x.key !== f.key))}>
                  ×
                </button>
              </span>
            ))}
          </div>
        )}

        <label className="field">
          <span className="field-label">Comes after</span>
          <input
            value={after}
            inputMode="numeric"
            placeholder="Items to finish first, like #12, 14"
            onChange={(e) => setAfter(e.target.value)}
          />
        </label>

        <label className="field">
          <span className="field-label">Piece of</span>
          <input
            value={partOf}
            inputMode="numeric"
            placeholder="The item it's part of, like #7"
            onChange={(e) => setPartOf(e.target.value)}
          />
        </label>

        <label className="field">
          <span className="field-label">Repository</span>
          {/* An edit can change an item's repository, not take it off (#679). */}
          <RepoSelect value={folder} onChange={setFolder} none={item?.project ? undefined : "Not sure yet"} disabled={!!item?.checkout} host={host} />
        </label>
      </main>
      </HostGate>

      <footer className="dock item-dock">
        <button className="primary save" disabled={busy || sending || empty} onClick={() => void save(null)}>
          Save
        </button>
        {(id === null || item?.status === "open") && (
          <button className="ghost launch" disabled={busy || sending || empty || !folder} onClick={() => void save("refine")}>
            {item?.refining ? "Open refining" : "Refine"}
          </button>
        )}
        <button
          className="ghost launch"
          disabled={busy || sending || empty || !folder || running || (item !== null && item.status !== "open")}
          onClick={() => void save("launch")}
        >
          {busy ? "Saving…" : early.label ? early.label : item?.sessions?.length ? "Save & relaunch" : "Save & launch"}
        </button>
      </footer>
    </div>
  );
}
