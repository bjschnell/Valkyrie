import { useEffect, useRef, useState } from "react";
import { MemoryTabs } from "./Nav";
import type { Decision, Lesson } from "../proto";
import { byProject, inFull, layerWords, matches, pinnable, served, shelf as shelfOf } from "../lib/decisions";
import { atHost, HASH, SHELF_HASH, type MemoryShelf } from "../lib/routes";
import { HOME, sessionHash } from "../lib/fleet";
import { HostGate, HostPicker, usePicked } from "./HostPicker";
import { USER_SCOPE, scopeName } from "../lib/scope";
import { age } from "../lib/time";
import { allDecisions, allLessons, forgetLesson, proposalPushesOn, review, servedTo, useApp } from "../store";
import { DecisionEditor, DecisionReview, ToReview } from "./Decisions";
import { useCached } from "../cache";
import { Loading } from "./bits";
import { EmptyState, ErrorState } from "./states";
import { Back, Chevron } from "./icons";
import { Markdown } from "./Markdown";
import { usePageKeys } from "../lib/pageKeys";
import { useDesktop, useWide } from "./Terminal";

/** Every project's decisions and the retro's lessons, either missing when it
 * can't be asked; null when neither can. */
export async function fetchMemory(host: string = HOME): Promise<{ decisions: Decision[] | null; lessons: Lesson[] | null } | null> {
  const [decisions, lessons] = await Promise.all([allDecisions(host), allLessons(host)]);
  return decisions || lessons ? { decisions, lessons } : null;
}

const home = () => {
  location.hash = "#/";
};

/** What each shelf is called on a phone's overview and in an empty state. */
const NAME: Record<MemoryShelf, string> = {
  decisions: "Decisions",
  review: "Review",
  skills: "Skills",
  policies: "Policies",
  habits: "Your habits",
  lessons: "Lessons",
};

/** What an empty shelf says to do next. Agents' proposals show under To review. */
const EMPTY_HINT: Record<MemoryShelf, string> = {
  decisions: "Agents propose decisions as they work; the ones you accept land here.",
  review: "What you accept is reviewed here, with the evidence on whether it works.",
  skills: "Agents propose procedures worth repeating; the ones you accept land here.",
  policies: "Agents propose policies; the ones you accept land here.",
  habits: "Valkyrie learns these from how you work, and they land here once you accept them.",
  lessons: "When an agent gets past a failure, the retro writes what to do instead on that moment, and it lands here.",
};

const ABOUT: Record<MemoryShelf, string> = {
  decisions:
    "Every agent gets constraints and the decisions you pin in full when it starts. The rest it gets as a title and reads when it needs to. Each pin takes up room in every session, so pin what holds everywhere.",
  review:
    "Each decision in use with the evidence on whether it works: what needs a look first, then those only past their review date, the ones with no evidence either way last. Keep what holds, reword what isn't landing, retire the rest.",
  skills: "Procedures you approved. Agents get each one's title, and read the steps when they do what it covers.",
  policies: "What Valkyrie does for you in this repository on its own, such as how far to ship and the checks to run first.",
  habits: "How you work in every project. They hold everywhere, so they have no scope and aren't pinned.",
  lessons:
    "What the retro learned from a failure, written on the moment it happened. Never told to agents: a search of past sessions shows it on top of that moment. Forget one so it isn't shown or written again.",
};

/** Read the memory again once the daemon says a proposal was answered (here or
 * anywhere), not when its card leaves: that's before the undo runs out. */
function useMemory() {
  // The picked host's (#492).
  const host = usePicked();
  const cached = useCached(`memory${atHost(host)}`, () => fetchMemory(host), undefined, host);
  const pushes = useApp((s) => proposalPushesOn(s, host));
  const seen = useRef(pushes);
  const { reload } = cached;
  useEffect(() => {
    if (seen.current === pushes) return;
    seen.current = pushes;
    void reload();
  }, [pushes, reload]);
  return cached;
}

/**
 * Everything Valkyrie remembers for agents, to review, reword, retire or bring
 * back: decisions, skills, policies and your habits (ADR-0007, ADR-0016), each a
 * tab (#253). Proposals wait on top, under To
 * review. A phone lands on an overview of the shelves instead of on Decisions.
 */
export function DecisionList({ shelf }: { shelf: MemoryShelf | null }) {
  const desktop = useDesktop();
  if (shelf === null && !desktop) return <MemoryHome />;
  if (shelf === "review") return <DecisionReview />;
  return <ShelfPage key={shelf ?? "decisions"} tab={shelf ?? "decisions"} />;
}

/** A phone's Memory: what waits on you, then the shelves in two lists, what
 * every agent is told and what's written down. */
function MemoryHome() {
  const { data: memory } = useMemory();
  const host = usePicked();
  // The unread count is home's docs.
  const unread = useApp((s) => (host === HOME ? s.unreadDocs : 0));
  const decisions = memory?.decisions ?? null;
  // Only a phone lands here, so the list keys have nothing to pick.
  const none = () => {};
  usePageKeys("decisions", { q: home, Escape: home, "/": none, j: none, k: none, Enter: none });
  const inUse = (t: MemoryShelf) => decisions?.filter((d) => d.status === "active" && shelfOf(d) === t).length;
  const told: MemoryShelf[] = ["decisions", "skills", "policies", "habits"];
  const lessons = memory?.lessons?.length;
  const link = (label: string, hash: string, n?: number, sub?: string) => (
    <a key={hash} className="row mem-link" href={hash}>
      <span className="row-main">
        <span className="row-name">{label}</span>
        {sub && <span className="row-sub">{sub}</span>}
      </span>
      {n !== undefined && <span className="count">{n}</span>}
      <Chevron />
    </a>
  );
  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={home}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Memory</h1>
        </div>
        <HostPicker />
      </header>
      <main className="inbox">
        <HostGate host={host}>
        <ToReview />
        <nav className="list" aria-label="Review what's in use">
          {link(NAME.review, SHELF_HASH.review, undefined, "is each decision working? keep, reword or retire")}
        </nav>
        <h2 className="section-title">Told to every agent</h2>
        <nav className="list" aria-label="Told to every agent">
          {told.map((t) => link(NAME[t], SHELF_HASH[t], inUse(t)))}
        </nav>
        <h2 className="section-title">Written down</h2>
        <nav className="list" aria-label="Written down">
          {link("Docs", HASH.docs, undefined, unread ? `${unread} unread` : undefined)}
          {link("Wiki", HASH.wiki)}
          {link(NAME.lessons, SHELF_HASH.lessons, lessons, "never told; past-session search shows them")}
        </nav>
        </HostGate>
      </main>
    </div>
  );
}

/** A row on a shelf: a decision or a lesson, keyed as the list picks it. */
type Row = { key: string; d: Decision; l?: undefined } | { key: string; l: Lesson; d?: undefined };

/** Lessons by project, by project name; each project's newest first, as listed. */
function lessonsByProject(list: Lesson[]): [string, Lesson[]][] {
  const groups = new Map<string, Lesson[]>();
  for (const l of list) groups.set(l.project, [...(groups.get(l.project) ?? []), l]);
  return [...groups.entries()].sort(([a], [b]) => scopeName(a).localeCompare(scopeName(b)));
}

function ShelfPage({ tab }: { tab: MemoryShelf }) {
  const host = usePicked();
  const { data: memory, failed: why, reload: load } = useMemory();
  const decisions = memory?.decisions ?? null;
  const lessons = memory?.lessons ?? null;
  const isLessons = tab === "lessons";
  const desktop = useDesktop();
  const wide = useWide();
  const [only, setOnly] = useState<string | null>(null);
  const [showEnded, setShowEnded] = useState(false);
  const [words, setWords] = useState("");
  const filter = useRef<HTMLInputElement>(null);

  const onShelf = isLessons ? [] : (decisions ?? []).filter((d) => shelfOf(d) === tab);
  const groups: [string, Row[]][] = isLessons
    ? lessonsByProject((lessons ?? []).filter((l) => matches(words, l.label.text, l.label.session))).map(([p, ls]) => [
        p,
        ls.map((l) => ({ key: `l${l.project}#${l.label.call}`, l })),
      ])
    : byProject(
        onShelf.filter((d) => matches(words, d.title, d.body, d.scope?.join(" "))),
        showEnded,
      ).map(([p, ds]) => [p, ds.map((d) => ({ key: `${d.project}#${d.id}`, d }))]);
  // The project picker lists every project on this tab, whatever the filter says.
  const projects = [...new Set(isLessons ? (lessons ?? []).map((l) => l.project) : onShelf.map((d) => d.project))].sort((a, b) =>
    scopeName(a).localeCompare(scopeName(b)),
  );
  const shown = groups.filter(([p]) => only === null || p === only);
  const loaded = isLessons ? lessons !== null : decisions !== null;

  // j/k pick a row and Enter opens it: in the column beside the list when
  // there's room, under its row when there isn't. Esc closes it, then goes back.
  const rows = shown.flatMap(([, rs]) => rs);
  const [sel, setSel] = useState(-1);
  const [opened, setOpened] = useState<string | null>(null);
  const open = rows.find((r) => r.key === opened) ?? null;
  const beside = wide && open !== null;
  const pickRow = (i: number) => {
    const next = Math.max(0, Math.min(rows.length - 1, i));
    setSel(next);
    // With one open beside the list, it follows what's picked, as a reader does.
    if (beside && rows[next]) setOpened(rows[next].key);
    document.querySelectorAll<HTMLElement>(".mem-slot")[next]?.scrollIntoView({ block: "nearest" });
  };
  const toggle = (key: string) => {
    setOpened((was) => (was === key ? null : key));
    setSel(rows.findIndex((r) => r.key === key));
  };
  const close = () => setOpened(null);
  usePageKeys("decisions", {
    q: home,
    Escape: () => (opened !== null ? close() : home()),
    "/": () => filter.current?.focus(),
    j: () => pickRow(sel + 1),
    k: () => pickRow(sel - 1),
    Enter: () => rows[sel] && toggle(rows[sel].key),
  });

  const page = (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={desktop ? home : () => (location.hash = HASH.memory)}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Memory</h1>
        </div>
        <HostPicker />
      </header>
      <MemoryTabs />

      <main className="inbox">
        <HostGate host={host}>
        {!isLessons && <ToReview />}
        <p className="decisions-about">{ABOUT[tab]}</p>
        <div className="memory-filters">
          <input
            ref={filter}
            className="memory-filter"
            type="search"
            placeholder="Filter by words"
            aria-label="Filter by words"
            value={words}
            onChange={(e) => setWords(e.target.value)}
            spellCheck={false}
          />
          {/* A forgotten lesson is gone, not ended: nothing to show it by. */}
          {!isLessons && <div className="seg" role="radiogroup" aria-label="Which">
            {[false, true].map((e) => (
              <button
                key={String(e)}
                role="radio"
                aria-checked={showEnded === e}
                className={`seg-item ${showEnded === e ? "on" : ""}`}
                onClick={() => setShowEnded(e)}
              >
                {e ? "ended" : "in use"}
              </button>
            ))}
          </div>}
        </div>
        {projects.length > 1 && (
          <div className="seg" role="radiogroup" aria-label="Project">
            {[null, ...projects].map((p) => (
              <button
                key={p ?? "all"}
                role="radio"
                aria-checked={only === p}
                className={`seg-item ${only === p ? "on" : ""}`}
                onClick={() => setOnly(p)}
              >
                {p === null ? "all" : scopeName(p)}
              </button>
            ))}
          </div>
        )}
        {!loaded && (why !== null || memory ? <ErrorState what={isLessons ? "the lessons" : "what Valkyrie remembers"} why={why ?? (memory ? "the daemon didn't answer" : null)} onRetry={load} /> : <Loading rows={5} />)}
        {loaded && shown.length === 0 && (
          <EmptyState
            title={words.trim() ? "Nothing matches those words" : `No ${showEnded ? "ended " : ""}${NAME[tab].toLowerCase()} yet`}
            hint={words.trim() || showEnded || only !== null ? undefined : EMPTY_HINT[tab]}
            action={
              words.trim()
                ? { label: "Clear the filter", run: () => setWords("") }
                : showEnded
                  ? { label: "Show what's in use", run: () => setShowEnded(false) }
                  : only !== null
                    ? { label: "Show every project", run: () => setOnly(null) }
                    : undefined
            }
          />
        )}
        {shown.map(([project, items]) => (
          <section key={project} className="mem-group">
            <h2 className="section-title">
              {scopeName(project)} <span className="count">{items.length}</span>
            </h2>
            <div className="list mem-list">
              {items.map((r) => {
                const picked = rows[sel]?.key === r.key;
                const isOpen = opened === r.key;
                return (
                  <div key={r.key} className={`mem-slot ${picked ? "picked" : ""}`}>
                    {r.d ? (
                      <DecisionRow d={r.d} tab={tab} picked={picked} open={isOpen} current={isOpen && wide} onToggle={() => toggle(r.key)} />
                    ) : (
                      <LessonRow l={r.l} picked={picked} open={isOpen} current={isOpen && wide} onToggle={() => toggle(r.key)} />
                    )}
                    {isOpen && !wide && <Detail row={r} onChange={load} inline />}
                  </div>
                );
              })}
            </div>
          </section>
        ))}
        </HostGate>
      </main>
    </div>
  );
  if (!beside || !open) return page;
  return (
    <div className="split split-side">
      {page}
      <div className="split-pane">
        <div className="mem-pane">
          <button className="ghost mem-pane-close" title="Close (Esc)" onClick={close}>
            Close
          </button>
          <Detail key={open.key} row={open} onChange={load} />
        </div>
      </div>
    </div>
  );
}

/** `inline` under its row, which already says its title and kind: the rest only. */
function Detail({ row, onChange, inline = false }: { row: Row; onChange: () => Promise<void>; inline?: boolean }) {
  return row.d ? (
    <DecisionDetail d={row.d} onChange={onChange} inline={inline} />
  ) : (
    <LessonDetail l={row.l} onChange={onChange} inline={inline} />
  );
}

/** A decision's row: its number, title, and how it reaches agents. */
function DecisionRow({
  d,
  tab,
  picked,
  open,
  current,
  onToggle,
}: {
  d: Decision;
  tab: MemoryShelf;
  picked: boolean;
  open: boolean;
  /** Its detail is in the column beside the list. */
  current: boolean;
  onToggle: () => void;
}) {
  const now = useApp((s) => s.now);
  const how = served(d);
  return (
    <button
      className={`row mem-row ${picked ? "picked" : ""} ${current ? "current" : ""}`}
      aria-expanded={open}
      aria-current={current || undefined}
      onClick={onToggle}
    >
      <span className="item-ref">#{d.id}</span>
      <span className="row-main">
        <span className="row-name">{d.title}</span>
        <span className="row-sub">
          <span className={`state-tag ${how.full ? "served-full" : ""} ${d.status === "active" ? "" : "served-ended"}`}>{how.word}</span>
          {/* Decisions hold every kind but skills and policies; the other shelves are one kind. */}
          {tab === "decisions" && <span className="tag">{d.kind}</span>}
          {d.fresh?.review && <span className="tag">still true?</span>}
        </span>
      </span>
      <span className="row-age">{age(d.updated * 1000, now)}</span>
    </button>
  );
}

/** Where it came from, as `valk decisions show` prints it. */
function Provenance({ d }: { d: Decision }) {
  const now = useApp((s) => s.now);
  const p = d.provenance;
  const by = { human: "you", valkyrie: "Valkyrie" }[p.by] ?? p.by;
  return (
    <div className="decision-by">
      by {by}
      {p.session && <> · {p.session}</>}
      {p.commit && <> · {p.commit.slice(0, 7)}</>}
      {" · "}
      {d.fresh?.confirmed ? <>confirmed {age(d.fresh.confirmed * 1000, now)} ago</> : <>changed {age(d.updated * 1000, now)} ago</>}
      {d.supersedes !== undefined && <> · replaced #{d.supersedes}</>}
      {d.superseded_by !== undefined && <> · replaced by #{d.superseded_by}</>}
    </div>
  );
}

/** A decision in full: its body, scope, how it's served and where it came from,
 * with Pin, Edit and Retire (or Restore). */
function DecisionDetail({ d, onChange, inline }: { d: Decision; onChange: () => Promise<void>; inline: boolean }) {
  const host = usePicked();
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  // Retiring asks twice: agents stop getting it from their next session.
  const [sure, setSure] = useState(false);
  // Read again either way: a refusal ("changed since you read it") is fixed by
  // what's there now.
  const act = async (action: Parameters<typeof review>[1]) => {
    setBusy(true);
    try {
      await review(d, action, host);
      await onChange();
    } finally {
      setBusy(false);
      setSure(false);
    }
  };
  const active = d.status === "active";
  return (
    <article className={`card decision-card mem-detail ${active && inFull(d) ? "in-full" : ""} ${active ? "" : "ended"}`}>
      {!inline && (
        <div className="card-head">
          <span className="tag">{d.kind}</span>
          <span className="card-name">#{d.id}</span>
          <span className="card-prog">{scopeName(d.project)}</span>
        </div>
      )}
      {editing ? (
        <DecisionEditor
          d={d}
          host={host}
          busy={busy}
          onDone={() => {
            setEditing(false);
            void onChange();
          }}
        />
      ) : (
        <>
          {!inline && <h2 className="decision-title">{d.title}</h2>}
          {d.body && <Markdown text={d.body} className={`decision-body ${d.kind}`} />}
          <dl className="mem-facts">
            {d.scope?.length ? (
              <>
                <dt>Applies to</dt>
                <dd className="mem-mono">{d.scope.join(", ")}</dd>
              </>
            ) : null}
            <dt>Served</dt>
            <dd>{served(d).line}</dd>
            {d.fresh?.review && (
              <>
                <dt>Still true?</dt>
                <dd>{d.fresh.review}</dd>
              </>
            )}
          </dl>
          {d.project !== USER_SCOPE && <Reached d={d} />}
          <Provenance d={d} />
          {active && (
            <div className="card-actions">
              <button
                className={`ghost no ${sure ? "item-sure" : ""}`}
                disabled={busy}
                onClick={() => (sure ? void act({ a: "retire" }) : setSure(true))}
              >
                {sure ? "Retire for good?" : "Retire"}
              </button>
              <button className="ghost" disabled={busy} onClick={() => setEditing(true)}>
                Edit
              </button>
              {pinnable(d) && (
                <button className="ghost" disabled={busy} onClick={() => void act({ a: d.pinned ? "unpin" : "pin" })}>
                  {d.pinned ? "Unpin" : "Pin"}
                </button>
              )}
            </div>
          )}
          {d.status === "retired" && (
            <div className="card-actions">
              <button className="primary" disabled={busy} onClick={() => void act({ a: "restore" })}>
                Restore
              </button>
            </div>
          )}
        </>
      )}
    </article>
  );
}

/** The sessions it reached lately, from the serving log (backlog #256): each
 * once, how, and when last; a running one opens. Habits hold in every project,
 * so no one project's log has them. */
function Reached({ d }: { d: Decision }) {
  const now = useApp((s) => s.now);
  const host = usePicked();
  const { data: list, failed, reload } = useCached(`served:${d.project}#${d.id}${atHost(host)}`, () => servedTo(d, host), undefined, host);
  return (
    <section className="mem-reached" aria-label="Sessions it reached">
      <h3 className="mem-reached-head">
        Reached {list && list.length > 0 && <span className="count">{list.length}</span>}
      </h3>
      {!list && (failed ? <ErrorState what="where it was served" why={failed} onRetry={reload} /> : <Loading rows={2} />)}
      {list && list.length === 0 && (
        <p className="mem-reached-none">
          {d.status === "active" ? "No session got it in the last 90 days." : "No session got it in the last 90 days it was in use."}
        </p>
      )}
      {list && list.length > 0 && (
        <ul className="mem-reached-list">
          {list.map((r, i) => (
            <li key={`${r.what}:${r.first}:${i}`}>
              {r.session != null ? (
                <a className="mem-reached-what" href={sessionHash(r.session, host)}>
                  {r.what}
                </a>
              ) : (
                <span className="mem-reached-what">{r.what}</span>
              )}
              <span className="mem-reached-how">
                {[r.agent, layerWords(r.layers), r.session !== undefined ? "running" : null].filter(Boolean).join(" · ")}
              </span>
              <span className="row-age">{age(r.last * 1000, now)}</span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

const firstLine = (text: string) => text.split("\n", 1)[0];
/** The Valkyrie session a lesson was written in, if it was. */
const sessionOf = (l: Lesson) => (l.label.session === "none" || !l.label.session ? null : l.label.session);
/** The moment as a past-session search hit names it: `3a345b16:toolu_013HPCR7`. */
const momentRef = (l: Lesson) => `${l.label.conversation.slice(0, 8)}:${l.label.call.slice(0, 14)}`;

/** A lesson's row: its title, whether it's stale, and the session it came from. */
function LessonRow({
  l,
  picked,
  open,
  current,
  onToggle,
}: {
  l: Lesson;
  picked: boolean;
  open: boolean;
  current: boolean;
  onToggle: () => void;
}) {
  const now = useApp((s) => s.now);
  return (
    <button
      className={`row mem-row ${picked ? "picked" : ""} ${current ? "current" : ""}`}
      aria-expanded={open}
      aria-current={current || undefined}
      onClick={onToggle}
    >
      <span className="row-main">
        <span className="row-name">{firstLine(l.label.text)}</span>
        <span className="row-sub">
          {l.stale && <span className="state-tag state-text-stale">stale</span>}
          <span className="tag">{sessionOf(l) ?? momentRef(l)}</span>
        </span>
      </span>
      <span className="row-age">{age(l.label.created * 1000, now)}</span>
    </button>
  );
}

/** A lesson in full: where its moment is, and Forget, which asks once more since
 * it can't be taken back. */
function LessonDetail({ l, onChange, inline }: { l: Lesson; onChange: () => Promise<void>; inline: boolean }) {
  const host = usePicked();
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState(false);
  const forget = async () => {
    setBusy(true);
    try {
      if (await forgetLesson(l, host)) await onChange();
    } finally {
      setBusy(false);
      setSure(false);
    }
  };
  const [title, ...rest] = l.label.text.split("\n");
  const session = sessionOf(l);
  return (
    <article className={`card decision-card mem-detail ${l.stale ? "stale" : ""}`}>
      {!inline && (
        <div className="card-head">
          <span className="tag">lesson</span>
          <span className="card-name">{title}</span>
          <span className="card-prog">{scopeName(l.project)}</span>
        </div>
      )}
      {rest.join("\n").trim() && <p className="lesson-text">{rest.join("\n").trim()}</p>}
      <dl className="mem-facts">
        {l.stale && (
          <>
            <dt>May be out of date</dt>
            <dd>{l.stale}</dd>
          </>
        )}
        <dt>Moment</dt>
        <dd className="mem-mono">{momentRef(l)}</dd>
        <dt>Served</dt>
        <dd>Never told to agents; a search of past sessions shows it on top of this moment.</dd>
      </dl>
      <div className="decision-by">
        by the retro · {session ? `in ${session}` : "outside a session"}
        {l.label.commit && <> · at {l.label.commit.slice(0, 7)}</>}
      </div>
      <div className="card-actions">
        <button className={`ghost no ${sure ? "item-sure" : ""}`} disabled={busy} onClick={() => (sure ? void forget() : setSure(true))}>
          {sure ? "Forget for good" : "Forget"}
        </button>
      </div>
    </article>
  );
}
