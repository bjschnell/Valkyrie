import { base, kept } from "../lib/backlog";
import { STAGES, flowLine } from "../lib/flow";
import { sessionHash } from "../lib/fleet";
import { HASH } from "../lib/routes";
import { loud, tileKey, tileTally, type Tile, type TileGroup } from "../lib/tiles";
import { age } from "../lib/time";
import { useApp } from "../store";
import { FeatureLink, Node, type NameOf } from "./Flow";
import { usePicked } from "./HostPicker";

/** Opens a tile: the session on it, else its card on the board. */
export function openTile(t: Tile, host: string): void {
  if (t.session) location.hash = sessionHash(t.session.id, host);
  else if (t.item) {
    useApp.setState({ focusItem: t.item.id });
    location.hash = HASH.backlog;
  }
}

/** What a tile is called: its item's number, else its session. */
const named = (t: Tile, name: NameOf) => (t.lead ? "orchestrator" : t.item ? name(t.item) : (t.session?.name ?? ""));

const Tally = ({ tiles }: { tiles: Tile[] }) => (
  <span className="flow-tally">
    {tileTally(tiles).map((n) => (
      <span key={n.state} className={`flow-${n.state}`}>
        {n.text}
      </span>
    ))}
  </span>
);

/**
 * Flow as tiles (#483): every agent and item under way on one screen. What's yours to
 * act on is large and tinted, with words; the rest is an icon, a number and how far
 * it is, so with many agents the few that need you are the ones you see.
 */
export function FlowTiles({ groups, at, name }: { groups: TileGroup[]; at: string | null; name: NameOf }) {
  if (!groups.length) {
    return (
      <div className="calm backlog-calm">
        <div className="calm-title">No agents at work</div>
        <div className="calm-sub">Each agent you start shows here as a tile, and grows when it needs you.</div>
      </div>
    );
  }
  return (
    <div className="flow-tiles">
      {groups.map((g) => {
        const [key, title] = g.under === "alone" ? ["alone", "On their own"] : g.under === "none" ? ["none", "No backlog item"] : [`i${g.under.id}`, g.under.title];
        return (
          <section className="flow-panel" key={key} aria-label={title}>
            <header className="flow-head">
              {typeof g.under !== "string" && <span className="flow-num">{name(g.under)}</span>}
              <h2>{typeof g.under === "string" ? title : <FeatureLink root={g.under} />}</h2>
              <Tally tiles={g.tiles} />
            </header>
            <div className="flow-grid">
              {g.tiles.map((t) => (
                <OneTile key={tileKey(t)} tile={t} name={name} picked={at === tileKey(t)} />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}

function OneTile({ tile: t, name, picked }: { tile: Tile; name: NameOf; picked: boolean }) {
  const now = useApp((s) => s.now);
  const host = usePicked();
  const line = flowLine(t, (since) => age(since, now));
  const big = loud(t);
  const title = t.lead ? "Feature orchestrator" : t.item ? `${named(t, name)} ${t.item.title}` : named(t, name);
  // A small tile's repository has its own line: beside the number there's no room for it.
  const bare = t.item && !t.lead ? `#${t.item.number}` : null;
  const repo = !big && bare && t.item?.project && named(t, name) !== bare ? base(t.item.project) : null;
  const says = [`${title}${t.item && kept(t.item) ? ", yours" : ""}`, ...(t.stage === null ? [] : [STAGES[t.stage]]), line].join(". ");
  return (
    <button
      className={`flow-tile flow-${t.state} ${big ? "loud" : ""} ${t.item && !t.lead ? "" : "wide"} ${picked ? "picked" : ""}`}
      data-tile={tileKey(t)}
      aria-label={says}
      title={says}
      onClick={() => openTile(t, host)}
    >
      <Node state={t.state} size={big ? 24 : 16} />
      {big ? (
        <span className="flow-tile-says">
          <strong>{title}</strong>
          <span className="flow-line">{line}</span>
        </span>
      ) : (
        <span className="flow-tile-name">{repo ? bare : named(t, name)}</span>
      )}
      {repo && <span className="flow-tile-repo">{repo}</span>}
      {!big && t.stage !== null && (
        <span className="flow-tile-bar" aria-hidden>
          {STAGES.map((s, i) => (
            <span key={s} className={i <= t.stage! ? "on" : ""} />
          ))}
        </span>
      )}
    </button>
  );
}
