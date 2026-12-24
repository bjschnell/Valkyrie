import { useEffect, useMemo, useState } from "react";
import { allFeatures, boardStep, featureFinished, inRepo } from "../lib/backlog";
import { itemHash } from "../lib/routes";
import { usePageKeys } from "../lib/pageKeys";
import { itemsOn, useApp } from "../store";
import { ItemCard, LANES_SIDE, RepoPicker, useRepoFilter } from "./Backlog";
import { Features, useFeatures } from "./Features";
import { Flow, StartOrchestrator, flowRows, openFlow, useFlow } from "./Flow";
import { HostGate, HostPicker, usePicked } from "./HostPicker";
import { Back } from "./icons";
import { WorkTabs } from "./Nav";
import { useMedia } from "./Terminal";

/** How many features are unfinished, for the tab's count, in the repository shown. */
export function useFeatureCount(): number {
  const host = usePicked();
  const all = useApp((s) => itemsOn(s, host));
  const { repo } = useRepoFilter(all);
  return useMemo(() => allFeatures(all).filter((f) => inRepo(f.root, repo) && !featureFinished(f)).length, [all, repo]);
}

/**
 * Work (#575): how what's under way is going, where the Backlog is what to pick
 * up. Flow (#538) is what's in flight by stage, Features (#408, #484) each
 * feature as a tree; Watch, its third tab, is a page of its own (`Watch`).
 */
export function Work({ tab, feature }: { tab: "flow" | "features"; feature?: number }) {
  const featView = tab === "features";
  const flowView = tab === "flow";
  // The picked host's items (#492); every card below acts on it.
  const host = usePicked();
  const all = useApp((s) => itemsOn(s, host));
  const { repo, choices, pick, showAll } = useRepoFilter(all);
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

  // What's under way, by stage, every kind of it.
  const panels = useFlow(repo, flowView);
  const inFlow = useMemo(() => flowRows(panels), [panels]);
  const [starting, setStarting] = useState<number | null>(null);
  const toStart = panels.find((p) => p.root.id === starting && !p.orchestrator);
  const [cur, setCur] = useState<number | null>(null);
  useEffect(() => setCur(null), [tab]);

  const move = (key: "j" | "k" | "h" | "l") => {
    if (featView) return features.step(key);
    const next = boardStep([inFlow.length], cur === null ? null : [0, cur], key);
    setCur(next ? next[1] : null);
    if (!next) return;
    const id = inFlow[next[1]].item.id;
    document.querySelector<HTMLElement>(`.flow [data-item="${id}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  const open = () => {
    if (featView) return features.enter();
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
    q: () => (location.hash = "#/"),
    j: () => move("j"),
    k: () => move("k"),
    h: () => move("h"),
    l: () => move("l"),
    Enter: open,
    Escape: () => {
      features.escape();
      setCur(null);
    },
  });

  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={() => (location.hash = "#/")}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Work</h1>
        </div>
        <HostPicker />
      </header>
      <WorkTabs features={features.unfinished} />
      <main className={`inbox backlog ${side ? "backlog-lanes" : ""}`}>
        <HostGate host={host}>
          {(choices.length > 1 || repo !== null) && (
            <div className="backlog-filter">
              <RepoPicker choices={choices} repo={repo} pick={pick} />
            </div>
          )}
          {featView && <Features at={features} side={side} card={(p) => <ItemCard key={p.item.id} depth={0} {...p} />} />}
          {flowView && <Flow panels={panels} cur={cur} onStart={(p) => setStarting(p.root.id)} />}
          {toStart && <StartOrchestrator panel={toStart} onClose={() => setStarting(null)} />}
          {(featView ? features.open !== null : inFlow.length > 0) && side && (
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
              <span>
                <kbd>Esc</kbd> close
              </span>
              <span className="lane-keys-why">
                {featView
                  ? "A feature is an item and what waits on it (--after) or is a piece of it (--parent)."
                  : "Dots turn only while an agent's turn is running."}
              </span>
            </p>
          )}
        </HostGate>
      </main>
    </div>
  );
}
