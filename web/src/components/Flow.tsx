import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { BRIEF_AGENTS, base, inRepo, kept, startAgent, type BriefAgent, type RepoFilter } from "../lib/backlog";
import { AHEAD_DRAWN, STAGES, aheadWord, flagsIn, flow, flowLine, handover, handoverUnstarted, tally, type Branch, type FlowState, type Panel } from "../lib/flow";
import { HOME, sessionHash } from "../lib/fleet";
import { featureHash, HASH } from "../lib/routes";
import { useReadPrs } from "../lib/readPrs";
import { tiles, tilesIn, type TileGroup } from "../lib/tiles";
import { age } from "../lib/time";
import type { Item, QueueItem, WatchedPr } from "../proto";
import { bootOn, changeItem, itemsOn, launchItem, sessionsOn, supervisorWatch, toast, useApp } from "../store";
import { usePicked } from "./HostPicker";
import { ReviewsCheck, useReviewed } from "./Reviews";
import { Whose } from "./Whose";

const NO_QUEUE: QueueItem[] = [];

/** The picked host's work in flight (#538), in one repository or all: as rows, and as
 * tiles (#483). */
export function useFlow(repo: RepoFilter, shown: boolean): { panels: Panel[]; groups: TileGroup[] } {
  const host = usePicked();
  const items = useApp((s) => itemsOn(s, host));
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const queue = useApp((s) => (host === HOME ? s.queue : (s.hosts[host]?.queue ?? NO_QUEUE)));
  const [prs, setPrs] = useState<WatchedPr[]>([]);
  // An answer about another host, or from before this was hidden, is dropped.
  const asked = useRef({});
  useEffect(() => setPrs([]), [host]);
  useEffect(() => {
    asked.current = {};
  }, [host, shown]);
  // Without an answer (an older daemon), a PR reads as open and no more.
  const read = (fresh: boolean) => {
    const at = asked.current;
    supervisorWatch(host, fresh).then((w) => at === asked.current && setPrs(w.prs), () => {});
  };
  useReadPrs(shown, host, read);
  // An item that changed may name a new one.
  const had = useRef(items);
  useEffect(() => {
    if (shown && had.current !== items) read(false);
    had.current = items;
  }, [shown, items]);
  return useMemo(() => {
    const flags = flagsIn(queue);
    // Worked out again whenever the PRs are read.
    const seen = { items, sessions, boot, flags, prs, now: Date.now() };
    const panels = flow(seen);
    return { panels: panels.filter((p) => inRepo(p.root, repo)), groups: tilesIn(tiles(seen, panels), repo) };
  }, [items, sessions, boot, queue, prs, repo]);
}

/** What an item is called on this screen: `#1`, or `api#1` (`itemRefIn`). */
export type NameOf = (item: Item) => string;

/** What j/k steps through: each feature's orchestrator, then its branches. */
export const flowRows = (panels: Panel[]): { item: Item; panel: Panel; head: boolean }[] =>
  panels.flatMap((panel) => [
    ...(panel.kind === "feature" ? [{ item: panel.root, panel, head: true }] : []),
    ...panel.branches.map((b) => ({ item: b.item, panel, head: false })),
  ]);

/** Opens what's at the cursor: the session on it, else its card on the board. */
export function openFlow(item: Item, session: number | undefined, host: string): void {
  if (session !== undefined) location.hash = sessionHash(session, host);
  else {
    useApp.setState({ focusItem: item.id });
    location.hash = HASH.backlog;
  }
}

/**
 * Flow (#538): the work in flight as a graph. A feature fans out from its
 * orchestrator, a branch for each piece; an item on its own is one line. Only the
 * circle a branch is at has a color and an icon, and it spins only while an
 * agent's turn is running.
 */
export function Flow({ panels, cur, name, onStart }: { panels: Panel[]; cur: number | null; name: NameOf; onStart: (p: Panel) => void }) {
  const features = panels.filter((p) => p.kind !== "single");
  const singles = panels.filter((p) => p.kind === "single");
  const at = cur === null ? null : (flowRows(panels)[cur]?.item.id ?? null);
  if (!panels.length) {
    return (
      <div className="calm backlog-calm">
        <div className="calm-title">Nothing in flight</div>
        <div className="calm-sub">Start an agent on an item from the Board, and its way through the stages shows here.</div>
      </div>
    );
  }
  return (
    <div className="flow">
      {features.map((p) => (
        <FeaturePanel key={p.root.id} panel={p} at={at} name={name} onStart={() => onStart(p)} />
      ))}
      {singles.length > 0 && (
        <section aria-labelledby="flow-alone">
          <h2 className="flow-alone-title" id="flow-alone">
            On their own
          </h2>
          <div className="flow-alone">
            {singles.map((p) => (
              <div className="flow-panel" key={p.root.id}>
                <StageNames />
                <BranchRow branch={p.branches[0]} name={name} picked={at === p.root.id} />
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

/** A feature's name, leading to it in Features (#750). */
export const FeatureLink = ({ root }: { root: Item }) => (
  <a className="flow-feature" href={featureHash(root.id)} title="See it in Features">
    {root.title}
  </a>
);

function FeaturePanel({ panel, at, name, onStart }: { panel: Panel; at: number | null; name: NameOf; onStart: () => void }) {
  const host = usePicked();
  const items = useApp((s) => itemsOn(s, host));
  const { root, branches, orchestrator, finished, unstarted } = panel;
  const hidden = unstarted.length - AHEAD_DRAWN;
  const rest = [hidden > 0 ? `${hidden} more not started` : "", finished ? `${finished} more finished` : ""].filter(Boolean);
  const led = panel.kind === "feature";
  return (
    <section className="flow-panel" aria-label={`${led ? "Feature" : "Chain"}: ${root.title}`}>
      <header className="flow-head">
        <span className="flow-num">{name(root)}</span>
        <h2>
          <FeatureLink root={root} />
        </h2>
        <span className="flow-tally">
          {tally(panel).map((t) => (
            <span key={t.state} className={`flow-${t.state}`}>
              {t.text}
            </span>
          ))}
        </span>
      </header>
      <div
        className={`flow-graph ${led ? "led" : ""} ${orchestrator ? "" : "off"} ${branches.length ? "" : "bare"}`}
        style={{ "--n": branches.length } as CSSProperties}
      >
        {led && <Orchestrator panel={panel} picked={at === root.id} onStart={onStart} />}
        {led && branches.length > 0 && <Fan n={branches.length} />}
        {branches.length > 0 && (
          <div className="flow-branches">
            <StageNames />
            {branches.map((b) => (
              <BranchRow key={b.item.id} branch={b} name={name} picked={!(led && b.item.id === root.id) && at === b.item.id} />
            ))}
          </div>
        )}
      </div>
      {unstarted.length > 0 && (
        <ul className="flow-todo" aria-label="Not started">
          {unstarted.slice(0, AHEAD_DRAWN).map((i) => (
            <li key={i.id}>
              <button onClick={() => openFlow(i, undefined, host)}>
                <span className="flow-todo-word">{aheadWord(i, items)}</span>
                <span className="flow-num">{name(i)}</span>
                <span className="flow-title">{i.title}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {(rest.length > 0 || (led && !orchestrator)) && (
        <footer className="flow-foot">
          {rest.length > 0 && <a href={featureHash(root.id)}>{rest.join(" · ")}</a>}
          {led && !orchestrator && <span>A feature orchestrator starts pieces, chases stalls and lines up merges.</span>}
        </footer>
      )}
    </section>
  );
}

/** The feature's root: the agent driving it, or the place for one. */
function Orchestrator({ panel, picked, onStart }: { panel: Panel; picked: boolean; onStart: () => void }) {
  const now = useApp((s) => s.now);
  const host = usePicked();
  const o = panel.orchestrator;
  const can = panel.root.status === "open" && !!panel.root.project;
  if (!o) {
    return (
      <div className={`flow-root ${picked ? "picked" : ""}`} data-item={panel.root.id}>
        <Node state="off" size={56} />
        <div className="flow-root-says">
          <strong>Feature orchestrator off</strong>
          <span className="muted">You're driving</span>
          <button className="ghost" disabled={!can} title={can ? undefined : "Accept the item and give it a repository first"} onClick={onStart}>
            Start
          </button>
        </div>
      </div>
    );
  }
  const line = flowLine(o, (t) => age(t, now));
  return (
    <button className={`flow-root ${picked ? "picked" : ""}`} data-item={panel.root.id} onClick={() => openFlow(o.item, o.session?.id, host)}>
      <Node state={o.state} size={56} />
      <span className="flow-root-says">
        <strong>Feature orchestrator</strong>
        <span className={`flow-${o.state}`} title={line}>
          {line}
        </span>
      </span>
    </button>
  );
}

const StageNames = () => (
  <div className="flow-stages" aria-hidden>
    {STAGES.map((s) => (
      <span key={s}>{s}</span>
    ))}
  </div>
);

function BranchRow({ branch: b, name, picked }: { branch: Branch; name: NameOf; picked: boolean }) {
  const now = useApp((s) => s.now);
  const host = usePicked();
  const line = flowLine(b, (t) => age(t, now));
  const who = b.session && `${b.session.status.agent} · ${b.session.name}`;
  return (
    <button
      className={`flow-branch ${picked ? "picked" : ""}`}
      data-item={b.item.id}
      aria-label={`${name(b.item)}${kept(b.item) ? ", yours," : ""} ${b.item.title}. ${STAGES[b.stage]}. ${line}`}
      onClick={() => openFlow(b.item, b.session?.id, host)}
    >
      <span className="flow-name">
        <span className="flow-num">
          {name(b.item)}
          {kept(b.item) && " yours"}
        </span>
        <span className="flow-title">{b.item.title}</span>
        {who && <span className="flow-who">{who}</span>}
      </span>
      <span className="flow-track" style={{ "--at": b.stage } as CSSProperties}>
        {STAGES.map((s, i) => (
          <span key={s} className={`flow-stop ${i < b.stage ? "passed" : i > b.stage ? "ahead" : "here"}`}>
            <Node state={i < b.stage ? "passed" : i > b.stage ? "ahead" : b.state} size={i === b.stage ? 28 : 18} />
          </span>
        ))}
      </span>
      <span className={`flow-line flow-${b.state} at-${b.stage}`} title={line}>
        <span className="flow-stage-here">{STAGES[b.stage]}. </span>
        {line}
      </span>
    </button>
  );
}

/** A branch's row height and where in it the circles sit, as in the stylesheet
 * (`--flow-row`, `--flow-mid`): the fan's lines end there. */
const ROW = 100;
const MID = 47;

/** The lines from the orchestrator to each branch. */
function Fan({ n }: { n: number }) {
  const h = n * ROW;
  return (
    <svg className="flow-fan" width="80" height={h} viewBox={`0 0 80 ${h}`} aria-hidden>
      {Array.from({ length: n }, (_, i) => (
        <path key={i} d={`M0 ${h / 2}C44 ${h / 2} 32 ${i * ROW + MID} 80 ${i * ROW + MID}`} />
      ))}
    </svg>
  );
}

const GLYPH: Partial<Record<Mark, string>> = {
  waiting: "M15 15l4.5 2.8",
  needs: "M15 8v8.5M15 21v.6",
  blocked: "M10.5 10.5l9 9M19.5 10.5l-9 9",
  stopped: "M12 10v10M18 10v10",
  done: "M9.5 15.5l4 4 7.5-8.5",
  shipped: "M9.5 15.5l4 4 7.5-8.5",
};

/** What a circle says beyond a branch's states: a stage's place, and where an item
 * stands on the Features tab's track (#484). */
type Mark = FlowState | "off" | "passed" | "ahead" | "next" | "open" | "shipped";

/** One circle. Its color says the state, and its icon says it again. */
export function Node({ state, size }: { state: Mark; size: number }) {
  return (
    <svg className={`flow-node flow-${state}`} width={size} height={size} viewBox="0 0 30 30" aria-hidden>
      <circle className="flow-ring" cx="15" cy="15" r="13.5" />
      {state === "working" && (
        <circle className="flow-spin" cx="15" cy="15" r="13" pathLength={100} />
      )}
      {state === "needs" && <circle className="flow-halo" cx="15" cy="15" r="13.5" />}
      {state === "waiting" && <path className="flow-hand" d="M15 15V7.5" />}
      {state === "review" && <circle className="flow-core" cx="15" cy="15" r="5.5" />}
      {(state === "off" || state === "next") && <path className="flow-play" d="M12.5 10.5v9l7-4.5z" />}
      {GLYPH[state] && <path className="flow-glyph" d={GLYPH[state]} />}
    </svg>
  );
}

const AGENT_KEY = "valk.backlog.agent";
const lastAgent = () => {
  try {
    return localStorage.getItem(AGENT_KEY);
  } catch {
    return null;
  }
};

/** What Start asks first (#538): each piece as it is, and what the orchestrator
 * does with it, so starting one on work under way holds no surprise. */
export function StartOrchestrator({ panel, name, onClose }: { panel: Panel; name: NameOf; onClose: () => void }) {
  const host = usePicked();
  const items = useApp((s) => itemsOn(s, host));
  const dialog = useRef<HTMLDialogElement>(null);
  const [agent, setAgent] = useState<BriefAgent>(() => startAgent(panel.root, lastAgent()));
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
  }, []);
  const { root } = panel;
  const reviewed = useReviewed(root);
  const [reviews, setReviews] = useState<boolean | null>(null);
  const start = async () => {
    if (busy) return;
    setBusy(true);
    try {
      // Refused or unanswered, it doesn't start on another choice than the one shown.
      if (reviews !== null && reviews !== reviewed && !(await changeItem(root.id, { do: "reviews", on: reviews }, host))) {
        setBusy(false);
        return;
      }
      await launchItem(root.id, agent, true, undefined, host);
      navigator.vibrate?.(10);
      onClose();
    } catch (e) {
      toast(`Couldn't start: ${(e as Error).message}`);
      setBusy(false);
    }
  };
  const going = panel.branches.filter((b) => b.state !== "done");
  return (
    <dialog
      ref={dialog}
      className="keys flow-start"
      aria-labelledby="flow-start-title"
      onClose={onClose}
      // Nothing in it takes text, so its keys don't reach the page's.
      onKeyDown={(e) => e.stopPropagation()}
      onClick={(e) => e.target === dialog.current && onClose()}
    >
      <div className="keys-box">
        <h2 className="keys-title" id="flow-start-title">
          Start a feature orchestrator on {name(root)}
        </h2>
        <div className="keys-body">
          <p className="flow-start-about">
            It picks up {root.title} where it is. Running agents keep running, and merging, shipping and accepting stay yours.
          </p>
          <ul className="flow-start-list">
            {going.map((b) => (
              <Piece key={b.item.id} item={b.item} name={name} state={b.state} does={handover(b)} />
            ))}
            {panel.unstarted.map((i) => (
              <Piece key={i.id} item={i} name={name} state="ahead" does={handoverUnstarted(i, items)} />
            ))}
          </ul>
          <ReviewsCheck on={reviews ?? reviewed ?? false} disabled={busy || reviewed === null} onPick={setReviews} />
        </div>
        <div className="keys-foot flow-start-foot">
          <label className="composer-chip">
            <span className="sr-only">Agent</span>
            <select value={agent} onChange={(e) => setAgent(e.target.value as BriefAgent)}>
              {BRIEF_AGENTS.map((a) => (
                <option key={a}>{a}</option>
              ))}
            </select>
            <span aria-hidden="true">{agent} ▾</span>
          </label>
          <span className="muted">in {root.project ? base(root.project) : ""}</span>
          <span className="flow-start-do">
            <button className="ghost" onClick={onClose}>
              Keep driving
            </button>
            <button className="primary" disabled={busy} autoFocus onClick={() => void start()}>
              {busy ? "Starting…" : "Start"}
            </button>
          </span>
        </div>
      </div>
    </dialog>
  );
}

const Piece = ({ item, name, state, does }: { item: Item; name: NameOf; state: FlowState | "ahead"; does: string }) => (
  <li>
    <Node state={state} size={24} />
    <span>
      <span className="flow-num">{name(item)}</span> <strong>{item.title}</strong>
      <span className="flow-start-does">{does}</span>
    </span>
    <Whose item={item} />
  </li>
);
