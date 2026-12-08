import { useEffect, useRef, useState } from "react";
import { stateLabel, program, type SessionInfo } from "../proto";
import { isNegative } from "../lib/choices";
import { answeringLabel } from "../lib/answering";
import { usePageKeys } from "../lib/pageKeys";
import { wrapShown } from "../lib/wrap";
import { answer, followBoard, setBoard, useApp } from "../store";
import { onBoard } from "../lib/board";
import { Back } from "./icons";
import { StateIcon } from "./bits";
import { ChatView } from "./Chat";
import { EmptyState } from "./states";

const open = (id: number) => {
  location.hash = `#/s/${id}`;
};

/**
 * The board (backlog #378): the conversations of the sessions you follow, side
 * by side, live. `f` on a session in the Inbox (or its menu) puts it here; the
 * daemon keeps which, so the TUI shows the same board. It holds four: a grid on
 * a wide screen, a row you swipe through on a phone. One tile is picked: j and
 * k move, Enter opens it, 1-9 answer it, f takes it off.
 */
export function Board() {
  const sessions = useApp((s) => s.sessions);
  const tiles = onBoard(sessions);
  const ids = tiles.map((s) => s.id).join(",");
  const [pick, setPick] = useState(0);
  const picked = Math.min(pick, Math.max(0, tiles.length - 1));
  const grid = useRef<HTMLDivElement>(null);

  // Follow what's on the board while it shows, and nothing once it's gone.
  useEffect(() => {
    followBoard(ids ? ids.split(",").map(Number) : []);
  }, [ids]);
  useEffect(() => () => followBoard([]), []);

  const move = (step: number) => {
    if (tiles.length === 0) return;
    const next = (picked + step + tiles.length) % tiles.length;
    setPick(next);
    grid.current
      ?.querySelectorAll<HTMLElement>(".tile")
      [next]?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "smooth" });
  };
  const here = tiles[picked];
  const prompt = useApp((s) => (here ? s.prompts[here.id] : undefined));
  const back = () => (location.hash = "#/");
  usePageKeys("board", {
    j: () => move(1),
    k: () => move(-1),
    Enter: () => here && open(here.id),
    f: () => here && void setBoard(here.id, false),
    Escape: back,
    q: back,
  });
  // 1-9 answer the picked tile with that choice, as on an Inbox card.
  const latest = useRef({ here, prompt });
  latest.current = { here, prompt };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey || !/^[1-9]$/.test(e.key)) return;
      if ((e.target as HTMLElement).closest("textarea, input, select, [contenteditable]")) return;
      const { here, prompt } = latest.current;
      const c = prompt?.choices.find((c) => c.n === Number(e.key));
      if (!here || !prompt || !c) return;
      e.preventDefault();
      void answer(here.id, prompt.choices, c);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <div className="page board-page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={back}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Board</h1>
          <div className="title-sub">
            {tiles.length === 0 ? "follow sessions side by side" : `${tiles.length} of 4 · live`}
          </div>
        </div>
      </header>
      {tiles.length === 0 ? (
        <main className="inbox">
          <EmptyState
            title="Nothing on the board"
            hint="Press f on a session in the Inbox, or choose Put on the board in its menu, to follow its work here beside the others. The board holds four."
            action={{ label: "Back to the Inbox", run: back }}
          />
        </main>
      ) : (
        <div ref={grid} className={`board board-${tiles.length}`}>
          {tiles.map((s, i) => (
            <Tile key={s.id} s={s} picked={i === picked} onPick={() => setPick(i)} />
          ))}
        </div>
      )}
    </div>
  );
}

function Tile({ s, picked, onPick }: { s: SessionInfo; picked: boolean; onPick: () => void }) {
  const chat = useApp((st) => st.boardChats[s.id] ?? null);
  const prompt = useApp((st) => st.prompts[s.id]);
  const queued = useApp((st) => st.queue.some((q) => q.session === s.id));
  const sent = useApp((st) => answeringLabel(st.answering[s.id], prompt?.choices ?? [], s.status.seq));
  const scroller = useRef<HTMLDivElement>(null);
  const state = s.exited !== null ? "exited" : s.status.state;
  const said = wrapShown(s.status.state, s.wrap) ?? s.status.summary;
  // The choices on its screen, while it waits on you.
  const choices = queued ? (prompt?.choices ?? []) : [];
  return (
    <section
      className={`tile state-${state} ${picked ? "picked" : ""}`}
      aria-label={s.name}
      aria-current={picked || undefined}
      onPointerDown={onPick}
    >
      <header className="tile-head">
        <StateIcon state={state} />
        <button className="tile-name" onClick={() => open(s.id)} title="Open it (Enter)">
          {s.name}
        </button>
        <span className="tile-state">{stateLabel(state)}</span>
        <span className="tile-prog">{program(s)}</span>
        <button className="tile-off" aria-label={`Take ${s.name} off the board`} title="Take it off the board (f)" onClick={() => void setBoard(s.id, false)}>
          ×
        </button>
      </header>
      {(said || s.report) && (
        <p className="tile-said">
          {said}
          {s.report ? <span className="report"> · {s.report}</span> : null}
        </p>
      )}
      <ChatView info={s} chat={chat} scroller={scroller} onTerminal={() => open(s.id)} />
      {choices.length > 0 && (
        <div className={`choices tile-choices ${sent !== null ? "answering" : ""}`} aria-busy={sent !== null}>
          {choices.map((c, i) => (
            <button
              key={i}
              className={`choice ${isNegative(c.label) ? "no" : i === 0 ? "yes" : ""} ${sent === c.label ? "sent" : ""}`}
              disabled={sent !== null}
              onClick={() => void answer(s.id, choices, c)}
            >
              {c.n !== undefined && <span className="choice-n">{c.n}</span>}
              {c.label}
            </button>
          ))}
        </div>
      )}
    </section>
  );
}
