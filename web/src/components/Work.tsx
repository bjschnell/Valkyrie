import { useEffect, useMemo, useState } from "react";
import { allFeatures, boardStep, inRepo, itemRefIn } from "../lib/backlog";
import { HASH, itemHash } from "../lib/routes";
import { tileKey } from "../lib/tiles";
import { usePageKeys } from "../lib/pageKeys";
import type { Item } from "../proto";
import { itemsOn, useApp } from "../store";
import { usePageBack } from "./BackTo";
import { ItemCard, LANES_SIDE, RepoPicker, useRepoFilter } from "./Backlog";
import { Features, useFeatures } from "./Features";
import { FlowTiles, openTile } from "./FlowTiles";
import { Flow, StartOrchestrator, flowRows, openFlow, useFlow } from "./Flow";
import { HostGate, HostPicker, usePicked } from "./HostPicker";
import { BacklogTabs } from "./Nav";
import { useMedia } from "./Terminal";

/** Whether Flow shows tiles or rows (#483), as last picked. */
const TILES_KEY = "valk.flow.tiles";
const tilesPicked = () => {
  try {
    return localStorage.getItem(TILES_KEY) === "1";
  } catch {
    return false;
  }
};

/**
 * Two pages over the same items (#575): Flow (#538), a section of its own, is
 * what's in flight by stage; Features (#408, #484), a tab of the Backlog (#750),
 * is each feature as a tree.
 */
export function Work({ tab, feature }: { tab: "flow" | "features"; feature?: number }) {
  const featView = tab === "features";
  const flowView = tab === "flow";
  // The picked host's items (#492); every card below acts on it.
  const host = usePicked();
  const all = useApp((s) => itemsOn(s, host));
  const { repo, choices, pick, showAll } = useRepoFilter(all);
  const pageBack = usePageBack();
  const side = useMedia(LANES_SIDE);

  // Each feature of this repository, one open as a tree. Every kind: a tree cut by
  // kind reads wrong.
  const feats = useMemo(() => allFeatures(all).filter((f) => inRepo(f.root, repo)), [all, repo]);
  const features = useFeatures(feats, feature, side);
  // An address naming a feature the filter hides shows every repository instead,
  // without keeping that choice.
  const addressed = feature === undefined ? undefined : all.find((i) => i.id === feature);
  useEffect(() => {
    if (addressed && !inRepo(addressed, repo)) showAll();
    // Only as the address changes: a repository picked after it wins.
  }, [addressed?.id]);

  const name = (i: Item) => itemRefIn(i, repo, choices.length);
  // What's under way, by stage, every kind of it.
  const { panels, groups } = useFlow(repo, flowView);
  const inFlow = useMemo(() => flowRows(panels), [panels]);
  const [asTiles, setAsTiles] = useState(tilesPicked);
  const flat = useMemo(() => groups.flatMap((g) => g.tiles), [groups]);
  // By name, not place: tiles move as agents start to need you.
  const [tile, setTile] = useState<string | null>(null);
  const pickView = (on: boolean) => {
    setAsTiles(on);
    setTile(null);
    setCur(null);
    try {
      localStorage.setItem(TILES_KEY, on ? "1" : "0");
    } catch {
      /* kept for this visit only */
    }
  };
  const [starting, setStarting] = useState<number | null>(null);
  const toStart = panels.find((p) => p.root.id === starting && !p.orchestrator);
  const [cur, setCur] = useState<number | null>(null);
  useEffect(() => setCur(null), [tab]);
  // Opened from a session (#752): its item, picked and in view. One the repository
  // filter hides shows them all instead, without keeping that choice.
  const focus = useApp((s) => s.focusFlow);
  useEffect(() => {
    if (!focus || !flowView) return;
    const row = inFlow.findIndex((r) => r.item.id === focus.item);
    const its = flat.filter((t) => t.item?.id === focus.item);
    const to = its.find((t) => t.session?.id === focus.session) ?? its[0];
    const found = asTiles ? to && `.flow-tiles [data-tile="${tileKey(to)}"]` : row >= 0 && `.flow [data-item="${focus.item}"]`;
    if (!found && repo !== null) return showAll();
    useApp.setState({ focusFlow: null });
    if (!found) return;
    if (asTiles) setTile(tileKey(to!));
    else setCur(row);
    document.querySelector<HTMLElement>(found)?.scrollIntoView({ block: "center" });
  }, [focus, flowView, inFlow, flat, asTiles, repo]);

  const move = (key: "j" | "k" | "h" | "l") => {
    if (featView) return features.step(key);
    if (asTiles) {
      const was = flat.findIndex((t) => tileKey(t) === tile);
      const to = boardStep([flat.length], was < 0 ? null : [0, was], key);
      const name = to && tileKey(flat[to[1]]);
      setTile(name);
      if (name) document.querySelector<HTMLElement>(`.flow-tiles [data-tile="${name}"]`)?.scrollIntoView({ block: "nearest" });
      return;
    }
    const next = boardStep([inFlow.length], cur === null ? null : [0, cur], key);
    setCur(next ? next[1] : null);
    if (!next) return;
    const id = inFlow[next[1]].item.id;
    document.querySelector<HTMLElement>(`.flow [data-item="${id}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  const open = () => {
    if (featView) return features.enter();
    if (asTiles) {
      const t = flat.find((t) => tileKey(t) === tile);
      if (t) openTile(t, host);
      return;
    }
    const at = cur === null ? undefined : inFlow[cur];
    if (!at) return;
    const branch = at.head ? at.panel.orchestrator : at.panel.branches.find((b) => b.item.id === at.item.id);
    if (at.head && !branch && at.item.status === "open" && at.item.project) setStarting(at.item.id);
    else openFlow(at.item, branch?.session?.id, host);
  };
  const newItem = () => (location.hash = itemHash("new", host));
  usePageKeys("work", {
    n: newItem,
    a: newItem,
    q: pageBack.leave,
    j: () => move("j"),
    k: () => move("k"),
    h: () => move("h"),
    l: () => move("l"),
    Enter: open,
    Escape: () => {
      features.escape();
      setCur(null);
      setTile(null);
    },
    t: () => flowView && pickView(!asTiles),
  });

  return (
    <div className="page">
      <header className="topbar">
        {pageBack.button}
        <div className="title">
          <h1 className="title-name">{flowView ? "Flow" : "Backlog"}</h1>
        </div>
        <HostPicker />
      </header>
      {featView && <BacklogTabs features={features.unfinished} at={HASH.features} />}
      <main className={`inbox backlog ${side ? "backlog-lanes" : ""}`}>
        <HostGate host={host}>
          {(choices.length > 1 || repo !== null || flowView) && (
            <div className="backlog-filter">
              <RepoPicker choices={choices} repo={repo} pick={pick} />
              {flowView && (
                <div className="seg flow-view" role="radiogroup" aria-label="Show Flow as">
                  {[false, true].map((on) => (
                    <button key={String(on)} role="radio" aria-checked={asTiles === on} className={`seg-item ${asTiles === on ? "on" : ""}`} onClick={() => pickView(on)}>
                      {on ? "Tiles" : "Rows"}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
          {featView && <Features at={features} side={side} card={(p) => <ItemCard key={p.item.id} depth={0} {...p} />} />}
          {flowView && asTiles && <FlowTiles groups={groups} at={tile} name={name} />}
          {flowView && !asTiles && <Flow panels={panels} cur={cur} name={name} onStart={(p) => setStarting(p.root.id)} />}
          {toStart && <StartOrchestrator panel={toStart} name={name} onClose={() => setStarting(null)} />}
          {(featView ? features.open !== null : (asTiles ? flat : inFlow).length > 0) && side && (
            <p className="lane-keys">
              <span>
                <kbd>j</kbd> <kbd>k</kbd> move
              </span>
              {featView && (
                <span>
                  <kbd>h</kbd> <kbd>l</kbd> list, tree
                </span>
              )}
              <span>
                <kbd>Enter</kbd> open
              </span>
              {flowView && (
                <span>
                  <kbd>t</kbd> {asTiles ? "rows" : "tiles"}
                </span>
              )}
              <span>
                <kbd>Esc</kbd> close
              </span>
              <span className="lane-keys-why">
                {featView
                  ? "A feature is an item and what waits on it (--after) or is a piece of it (--parent)."
                  : asTiles
                    ? "A large tile needs you, or its work has stopped."
                    : "Dots turn only while an agent's turn is running."}
              </span>
            </p>
          )}
        </HostGate>
      </main>
    </div>
  );
}
