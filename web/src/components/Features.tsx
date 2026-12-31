import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import {
  featureFinished,
  featureNext,
  featurePieces,
  featureProgress,
  featureStep,
  foldedItems,
  inPieceOrder,
  itemRef,
  kept,
  lane as laneOf,
  liveSession,
  mergeAfter,
  pieceState,
  pieceTally,
  priority,
  treeRows,
  type Feature,
  type Lane,
  type PieceState,
  type TreeRow,
} from "../lib/backlog";
import { HOME } from "../lib/fleet";
import { flagsIn, stands } from "../lib/flow";
import { featureHash } from "../lib/routes";
import { age } from "../lib/time";
import type { Item, QueueItem } from "../proto";
import { bootOn, itemsOn, sessionsOn, useApp } from "../store";
import { Node } from "./Flow";
import { usePicked } from "./HostPicker";
import { Chevron } from "./icons";

const NO_QUEUE: QueueItem[] = [];
/** How deep a tree steps in before the rest is drawn at that depth: a chain seven
 * long would leave its titles no room on a phone. */
const DEEPEST = { side: 6, phone: 3 };

/** Which feature the Features tab (#484) shows, what's folded in it, and the cursor.
 * `address` is the item its address names, if any. */
export function useFeatures(feats: Feature[], address: number | undefined, side: boolean) {
  const [want, setWant] = useState<number | null>(address ?? null);
  useEffect(() => {
    if (address !== undefined) setWant(address);
  }, [address]);
  const [showFinished, setShowFinished] = useState(false);
  const wanted = feats.find((f) => f.nodes.some((n) => n.item.id === want));
  const unfinished = feats.filter((f) => !featureFinished(f));
  const finished = feats.filter(featureFinished);
  const list = [...unfinished, ...finished.filter((f) => showFinished || f === wanted)];
  const open = wanted ?? list[0] ?? null;

  // A feature opens with its finished items folded; a finished one, with them shown.
  const [folds, setFolds] = useState<Record<number, boolean>>({});
  const unfolded = open !== null && (folds[open.root.id] ?? featureFinished(open));
  const folded = useMemo(() => (open ? foldedItems(open).length : 0), [open]);
  const rows = useMemo(() => (open ? treeRows(open, unfolded, side ? DEEPEST.side : DEEPEST.phone) : []), [open, unfolded, side]);
  const toggleFold = () => open && setFolds({ ...folds, [open.root.id]: !unfolded });

  const [opened, setOpened] = useState<number | null>(null);
  const toggle = (id: number) => setOpened((was) => (was === id ? null : id));

  // What j/k step through in the tree: the feature itself, its fold, its rows.
  const nav: (number | "fold")[] = open ? [open.root.id, ...(folded ? (["fold"] as const) : []), ...rows.map((r) => r.item.id)] : [];
  const [cur, setCur] = useState<[number, number] | null>(null);
  const at = open ? list.indexOf(open) : 0;
  const inTree = cur?.[0] === 1 ? (nav[Math.min(cur[1], nav.length - 1)] ?? null) : null;

  const pick = (f: Feature) => {
    setWant(f.root.id);
    setOpened(null);
    // In place: which feature is open is a choice on this page, not a page of its own.
    history.replaceState(history.state, "", featureHash(f.root.id));
  };
  return {
    list,
    unfinished: unfinished.length,
    finished: finished.length,
    showFinished,
    setShowFinished,
    open,
    unfolded,
    folded,
    rows,
    toggleFold,
    opened,
    toggle,
    pick,
    inList: cur?.[0] === 0,
    inTree,
    step: (key: "j" | "k" | "h" | "l") => {
      const next = featureStep([list.length, nav.length], at, cur, key);
      setCur(next);
      if (next?.[0] === 0 && next[1] !== at) pick(list[next[1]]);
    },
    enter: () => {
      if (cur?.[0] === 0) setCur([1, 0]);
      else if (inTree === "fold") toggleFold();
      else if (inTree !== null) toggle(inTree);
    },
    escape: () => {
      setOpened(null);
      setCur(null);
    },
  };
}

/** What a row says of how its work flows (#408), after where it stands: who's on it,
 * what should merge first, and its number. */
function rowBits(item: Item, items: Item[], state: PieceState, who: string | null): string[] {
  const first = mergeAfter(item, items);
  return [
    ...(who ? [who] : []),
    ...(first.length ? [`merge after ${first.map((b) => `#${b.number}`).join(" ")}`] : []),
    `#${item.number}`,
    ...(kept(item) ? ["yours"] : []),
    ...(state !== "done" && ["p0", "p1"].includes(priority(item)) ? [priority(item)] : []),
  ];
}

/** Where a feature stands: a segment for each item in it, the finished first. */
const Cells = ({ states, done }: { states: PieceState[]; done: number }) => (
  <span className="cells" role="img" aria-label={`${done} of ${states.length} done`}>
    {inPieceOrder(states).map((s, i) => (
      <span key={i} className={`cell piece-${s}`} />
    ))}
  </span>
);

const Tally = ({ states }: { states: PieceState[] }) =>
  pieceTally(states).map((t) => (
    <span key={t.state} className={`tally piece-${t.state}`}>
      <Node state={t.state === "done" ? "shipped" : t.state} size={12} />
      {t.text}
    </span>
  ));

/** The card a row opens: the board's, under the tree's own face for the item. */
export type Card = (p: { item: Item; lane: Lane; picked: boolean; open: boolean; onToggle: () => void; face: ReactNode }) => ReactNode;

/**
 * The Features tab (#408, #484): every feature on the left, the open one on the right
 * as a track. Its finished items fold into one row, so what's left comes first. A
 * phone shows the open one, then the others.
 */
export function Features({ at, side, card }: { at: ReturnType<typeof useFeatures>; side: boolean; card: Card }) {
  const host = usePicked();
  const now = useApp((s) => s.now);
  const items = useApp((s) => itemsOn(s, host));
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const queue = useApp((s) => (host === HOME ? s.queue : (s.hosts[host]?.queue ?? NO_QUEUE)));
  const { list, open, rows } = at;

  const flags = flagsIn(queue);
  const look = (item: Item, next: Item | null) => {
    const lane = laneOf(item, sessions, boot, items);
    const live = liveSession(item, sessions, boot);
    const at = stands(item, items, sessions, boot, flags);
    return { lane, who: live?.name ?? null, ...pieceState(item, lane, items, next?.id === item.id, at) };
  };

  const box = useRef<HTMLDivElement>(null);
  const cursor = at.inList ? open?.root.id : at.inTree;
  useEffect(() => {
    if (cursor != null) box.current?.querySelector(".picked")?.scrollIntoView({ block: "nearest" });
  }, [cursor, at.inList]);

  const entry = (f: Feature) => {
    const next = featureNext(f, items);
    const states = featurePieces(f).map((n) => look(n.item, next).state);
    const [done, of] = featureProgress(f);
    const tally = <Tally states={states} />;
    return (
      <button
        key={f.root.id}
        className={`feature-entry ${f === open ? "on" : ""} ${f === open && at.inList ? "picked" : ""}`}
        aria-current={f === open}
        onClick={() => {
          at.pick(f);
          // A phone has it at the top, over the list it was tapped in.
          if (!side) scrollTo({ top: 0 });
        }}
      >
        <span className="feature-entry-head">
          <span className="feature-entry-title">{f.root.title}</span>
          <span className="feature-entry-of">
            {done}/{of}
          </span>
        </span>
        <Cells states={states} done={done} />
        <span className="feature-tally">
          {pieceTally(states).length > 0 ? tally : featureFinished(f) ? "finished" : next ? `next #${next.number}` : "nothing ready to start"}
        </span>
      </button>
    );
  };

  const others = side ? list : list.filter((f) => f !== open);
  const picker = (
    <div className="feature-list" role="group" aria-label={side ? "Features" : "Other features"}>
      {others.map(entry)}
      {at.finished > 0 && (
        <button className="ghost lane-more" onClick={() => at.setShowFinished(!at.showFinished)}>
          {at.showFinished ? "Hide finished" : `Show ${at.finished} finished`}
        </button>
      )}
    </div>
  );
  if (!open) {
    return (
      <>
        <div className="calm backlog-calm">
          <div className="calm-title">{at.finished ? "Every feature is finished" : "No features yet"}</div>
          <div className="calm-sub">
            A feature is an item and what comes after it or is a piece of it. File the next part with <code>--after N</code> or{" "}
            <code>--parent N</code>, or set “After” in the item's editor.
          </div>
        </div>
        {at.finished > 0 && picker}
      </>
    );
  }

  const { root } = open;
  const next = featureNext(open, items);
  const [done, of] = featureProgress(open);
  const states = featurePieces(open).map((n) => look(n.item, next).state);
  const top = look(root, next);
  const rootOpen = at.opened === root.id;
  const heading = (
    <header className={`feature-head ${at.inTree === root.id ? "picked" : ""}`}>
      <div className="feature-name">
        <div className="feature-ref">
          <span>{itemRef(root)}</span>
          <span className={`piece-word piece-${top.state}`}>{top.word}</span>
          {top.who && <span>{top.who}</span>}
        </div>
        <h2>
          <button aria-expanded={rootOpen} onClick={() => at.toggle(root.id)}>
            {root.title}
          </button>
        </h2>
      </div>
      <span className="feature-score" aria-hidden>
        {done}
        <span>/{of}</span>
      </span>
      <Cells states={states} done={done} />
      <div className="feature-tally">
        {/* Beside the list, its entry there has the counts already. */}
        {!side && <Tally states={states} />}
        {next && next.id !== root.id && (
          <span className="tally piece-next">
            <Node state="next" size={12} />
            next #{next.number}
          </span>
        )}
        {!next && !featureFinished(open) && <span>nothing ready to start</span>}
      </div>
    </header>
  );
  const track = (
    <section key={root.id} className="feature" aria-label={`Feature: ${root.title}`}>
      {card({ item: root, lane: top.lane, picked: false, open: rootOpen, onToggle: () => at.toggle(root.id), face: heading })}
      <div className="track">
        {at.folded > 0 && (
          <button className={`track-fold ${at.inTree === "fold" ? "picked" : ""}`} aria-expanded={at.unfolded} onClick={at.toggleFold}>
            <Rail col={0} kind={rows.length ? "full" : "up"} lit />
            {at.folded} finished
            <Chevron />
          </button>
        )}
        {rows.map((row, i) => {
          const { item } = row;
          const seen = look(item, next);
          const picked = at.inTree === item.id;
          const face = (
            <TrackRow
              row={row}
              kids={(rows[i + 1]?.depth ?? 0) > row.depth}
              state={seen.state}
              word={seen.word}
              bits={rowBits(item, items, seen.state, seen.who)}
              age={age(item.updated * 1000, now)}
              picked={picked}
              open={at.opened === item.id}
              onToggle={() => at.toggle(item.id)}
            />
          );
          return card({ item, lane: seen.lane, picked, open: at.opened === item.id, onToggle: () => at.toggle(item.id), face });
        })}
      </div>
    </section>
  );
  return (
    <div className="features" ref={box}>
      {side ? picker : track}
      {side ? track : others.length + at.finished > 0 && picker}
    </div>
  );
}

/** A piece of the line down column `col`: past the row, or to or from its mark. */
const Rail = ({ col, kind, lit = false }: { col: number; kind: "full" | "up" | "down" | "elbow"; lit?: boolean }) => (
  <span className={`track-line track-line-${kind} ${lit ? "lit" : ""}`} style={{ "--col": col } as CSSProperties} aria-hidden />
);

/** An item on the track: its mark on the line, or a step in under what it hangs from. */
function TrackRow({
  row: { item, depth, rails, last },
  kids,
  state,
  word,
  bits,
  age,
  picked,
  open,
  onToggle,
}: {
  row: TreeRow;
  /** The next row hangs under this one. */
  kids: boolean;
  state: PieceState;
  word: string;
  bits: string[];
  age: string;
  picked: boolean;
  open: boolean;
  onToggle: () => void;
}) {
  const col = depth - 1;
  const lit = state === "done" && depth === 1;
  return (
    <>
      <button
        className={`track-row piece-${state} ${depth === 1 ? "" : "under"} ${picked ? "picked" : ""}`}
        style={{ "--col": col } as CSSProperties}
        aria-expanded={open}
        onClick={onToggle}
      >
        <span className="track-main">
          <span className="track-title">{item.title}</span>
          <span className="track-sub">
            <span className={`piece-word piece-${state}`}>{word}</span>
            <span>{bits.join(" · ")}</span>
          </span>
        </span>
        <span className="row-age">{age}</span>
      </button>
      {rails.slice(0, -1).map((on, i) => on && <Rail key={i} col={i} kind="full" />)}
      {depth === 1 ? (
        <>
          <Rail col={0} kind="up" lit={lit} />
          {(!last || kids) && <Rail col={0} kind="down" lit={lit} />}
        </>
      ) : (
        <>
          <Rail col={col - 1} kind="elbow" />
          {(!last || rails[col - 1]) && <Rail col={col - 1} kind="down" />}
          {kids && <Rail col={col} kind="down" />}
        </>
      )}
      <span className={`track-mark piece-${state}`} style={{ "--col": col } as CSSProperties}>
        <Node state={state === "done" ? "shipped" : state} size={depth === 1 ? 24 : 18} />
      </span>
    </>
  );
}
