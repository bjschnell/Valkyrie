import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { stateLabel, program, type SessionInfo } from "../proto";
import { isNegative } from "../lib/choices";
import { answeringLabel } from "../lib/answering";
import { usePageKeys } from "../lib/pageKeys";
import { wrapShown } from "../lib/wrap";
import { answer, followWatch, sendTo, setWatch, useApp } from "../store";
import { watchedAll, watchSplit, WATCH_MAX, type Watched } from "../lib/watch";
import { HOME, sessionHash, sessionKey } from "../lib/fleet";
import { HostTag } from "./Connections";
import { HASH } from "../lib/routes";
import { useFeatureCount } from "./Work";
import { WorkTabs } from "./Nav";
import { StateIcon } from "./bits";
import { ChatView } from "./Chat";
import { EmptyState } from "./states";

const open = (id: number, host: string = HOME) => {
  location.hash = sessionHash(id, host);
};

/**
 * Watch (backlog #378, #381), a tab of Work (#575): the conversations of the
 * sessions you watch, side by side, live. `f` on a session, open or picked
 * in the Inbox, the eye on its row, or Watch in its menu puts it here; the daemon keeps which (the wire calls it
 * the board), so the TUI's Watch shows the same ones. It holds four: a grid on a
 * wide screen, a row you swipe through on a phone. One tile is picked: j and k
 * move, Enter opens it, 1-9 answer it, / writes to it, f stops watching it.
 * Every connected host's watched sessions show here, four in all (#507); past
 * four, because a TUI on another host watches on its own, a line lists the rest.
 */
export function Watch() {
  const sessions = useApp((s) => s.sessions);
  const hosts = useApp((s) => s.hosts);
  const { tiles, more } = useMemo(
    () =>
      watchSplit(
        watchedAll(
          sessions,
          Object.entries(hosts)
            .filter(([, h]) => h.status === "open")
            .map(([name, h]) => ({ name, sessions: h.sessions })),
        ),
      ),
    [sessions, hosts],
  );
  const ids = tiles.map((w) => sessionKey(w.s.id, w.host)).join(",");
  const features = useFeatureCount();
  const [pick, setPick] = useState(0);
  const picked = Math.min(pick, Math.max(0, tiles.length - 1));
  const grid = useRef<HTMLDivElement>(null);

  // Follow what's watched while this shows, and nothing once it's gone.
  useEffect(() => {
    followWatch(tiles.map((w) => ({ id: w.s.id, host: w.host })));
  }, [ids]);
  useEffect(() => () => followWatch([]), []);

  const move = (step: number) => {
    if (tiles.length === 0) return;
    const next = (picked + step + tiles.length) % tiles.length;
    setPick(next);
    grid.current
      ?.querySelectorAll<HTMLElement>(".tile")
      [next]?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "smooth" });
  };
  const here = tiles[picked];
  const prompt = useApp((s) => (here ? s.prompts[sessionKey(here.s.id, here.host)] : undefined));
  const back = () => (location.hash = HASH.inbox);
  // `/` writes to the picked tile, as it types in the Inbox's composer.
  const write = () =>
    grid.current?.querySelectorAll<HTMLElement>(".tile")[picked]?.querySelector<HTMLInputElement>(".tile-say input")?.focus();
  usePageKeys("watch", {
    j: () => move(1),
    k: () => move(-1),
    Enter: () => here && open(here.s.id, here.host),
    f: () => here && void setWatch(here.s.id, false, here.host),
    "/": write,
    Escape: back,
    q: back,
  }, { blurOnEscape: true });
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
      void answer(here.s.id, prompt.choices, c, here.host);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <div className="page watch-page">
      <header className="topbar">
        <div className="title">
          <h1 className="title-name">Work</h1>
          <div className="title-sub">
            {tiles.length === 0 ? "sessions side by side, live" : `${tiles.length} of ${WATCH_MAX} · live`}
          </div>
        </div>
      </header>
      <WorkTabs features={features} />
      {tiles.length === 0 ? (
        <main className="inbox">
          <EmptyState
            title="Not watching anything"
            hint="Press f on a session, or choose Watch in its menu, to follow its work here beside the others. Watch holds four."
            action={{ label: "Back to Home", run: back }}
          />
        </main>
      ) : (
        <div ref={grid} className={`watch-grid watch-${tiles.length}`}>
          {tiles.map((w, i) => (
            <Tile key={sessionKey(w.s.id, w.host)} w={w} picked={i === picked} onPick={() => setPick(i)} />
          ))}
        </div>
      )}
      {more.length > 0 && <More more={more} />}
    </div>
  );
}

/** Watched past the four tiles (#507): a line that opens to the rest, each one
 * to open or stop watching, so none is hidden for good. */
function More({ more }: { more: Watched[] }) {
  const [shown, setShown] = useState(false);
  // j/k move down the names, Enter opens one (a button's own), Esc folds it up.
  const keys = (e: ReactKeyboardEvent<HTMLUListElement>) => {
    const rows = [...e.currentTarget.querySelectorAll<HTMLButtonElement>(".row-name")];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    const go = (n: number) => rows[Math.max(0, Math.min(rows.length - 1, n))]?.focus();
    if (e.key === "j" || e.key === "ArrowDown") go(at + 1);
    else if (e.key === "k" || e.key === "ArrowUp") go(at - 1);
    else if (e.key === "Escape") setShown(false);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  return (
    <section className="watch-more" aria-label="Also watched">
      <button className="watch-more-head" aria-expanded={shown} onClick={() => setShown((v) => !v)}>
        {more.length} more watched
        <span aria-hidden> {shown ? "▾" : "▸"}</span>
      </button>
      {shown && (
        <ul className="list" onKeyDown={keys}>
          {more.map(({ s, host }) => (
            <li key={sessionKey(s.id, host)} className="row watch-more-row">
              <button className="row-name" onClick={() => open(s.id, host)}>
                {s.name}
              </button>
              <span className="row-sub">
                <HostTag host={host} />
                {stateLabel(s.exited !== null ? "exited" : s.status.state)}
              </span>
              <button className="ghost" onClick={() => void setWatch(s.id, false, host)}>
                Stop watching
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function Tile({ w, picked, onPick }: { w: Watched; picked: boolean; onPick: () => void }) {
  const { s, host } = w;
  const key = sessionKey(s.id, host);
  const chat = useApp((st) => st.watchChats[key] ?? null);
  const prompt = useApp((st) => st.prompts[key]);
  const queued = useApp((st) => (host === HOME ? st.queue : (st.hosts[host]?.queue ?? [])).some((q) => q.session === s.id));
  const sent = useApp((st) => answeringLabel(st.answering[key], prompt?.choices ?? [], s.status.seq));
  const scroller = useRef<HTMLDivElement>(null);
  const state = s.exited !== null ? "exited" : s.status.state;
  const said = wrapShown(s.status.state, s.wrap, s.work) ?? s.status.summary;
  // The choices on its screen, while it waits on you.
  const choices = queued ? (prompt?.choices ?? []) : [];
  // What they answer, whole and just over them (#594); the line under its name is
  // the same question cut short.
  const question = choices.length > 0 ? prompt?.question : null;
  return (
    <section
      className={`tile state-${state} ${picked ? "picked" : ""}`}
      aria-label={s.name}
      aria-current={picked || undefined}
      onPointerDown={onPick}
    >
      <header className="tile-head">
        <StateIcon state={state} />
        <button className="tile-name" onClick={() => open(s.id, host)} title="Open it (Enter)">
          {s.name}
        </button>
        {host !== HOME && <HostTag host={host} />}
        <span className="tile-state">{stateLabel(state)}</span>
        <span className="tile-prog">{program(s)}</span>
        <button className="tile-off" aria-label={`Stop watching ${s.name}`} title="Stop watching it (f)" onClick={() => void setWatch(s.id, false, host)}>
          ×
        </button>
      </header>
      {!question && (said || s.report) && (
        <p className="tile-said">
          {said}
          {s.report ? <span className="report"> · {s.report}</span> : null}
        </p>
      )}
      <ChatView info={s} host={host} chat={chat} scroller={scroller} onTerminal={() => open(s.id, host)} />
      {question && (
        <p className="dock-question tile-question" id={`asked-${key}`}>
          {question}
        </p>
      )}
      {choices.length > 0 && (
        <div
          className={`choices tile-choices ${sent !== null ? "answering" : ""}`}
          role="group"
          aria-labelledby={question ? `asked-${key}` : undefined}
          aria-busy={sent !== null}
        >
          {choices.map((c, i) => (
            <button
              key={i}
              className={`choice ${isNegative(c.label) ? "no" : i === 0 ? "yes" : ""} ${sent === c.label ? "sent" : ""}`}
              disabled={sent !== null}
              onClick={() => void answer(s.id, choices, c, host)}
            >
              {c.n !== undefined && <span className="choice-n">{c.n}</span>}
              {c.label}
            </button>
          ))}
        </div>
      )}
      {s.exited === null && <Say s={s} host={host} />}
    </section>
  );
}

/**
 * One line to the agent, under its chat (#381): Enter types it in and sends it.
 * One line, since its terminal's modes aren't here to paste several with; Esc
 * gives the keys back to the page.
 */
function Say({ s, host }: { s: SessionInfo; host: string }) {
  const [text, setText] = useState("");
  return (
    <label className="tile-say">
      <span className="sr-only">Write to {s.name}</span>
      <input
        value={text}
        placeholder={`Write to ${s.name}…`}
        enterKeyHint="send"
        autoComplete="off"
        onChange={(e) => setText(e.target.value.replace(/[\r\n]+/g, " "))}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing) {
            e.preventDefault();
            if (sendTo(s.id, text, host)) setText("");
          }
        }}
      />
    </label>
  );
}
