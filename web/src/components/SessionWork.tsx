import { useContext, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { answerThrough, bootOn, closeOut, itemsOn, movesOn, pickHost, sessionsOn, toast, useApp } from "../store";
import { atPrompt, mergeIn, mockupHere } from "../lib/answers";
import { answeringLabel } from "../lib/answering";
import { asksIn } from "../lib/asks";
import { atIt, catchUp, waits, type CatchUp as Said } from "../lib/catchUp";
import { isNegative, type Choice } from "../lib/choices";
import { HOME, sessionKey } from "../lib/fleet";
import { UpNextContext } from "../lib/needing";
import { HASH, featureHash, itemHash, runHash } from "../lib/routes";
import { leadTo, leaveClosed, useOrigin } from "../lib/origin";
import { sessionWork, workLeft, workTally } from "../lib/backlog";
import { flagsIn, inFlow, STAGES, workState } from "../lib/flow";
import { onItem } from "../lib/tiles";
import { closeOut as offered } from "../lib/wrap";
import type { CloseAct, Item, Move, QueueItem, SessionInfo } from "../proto";
import { useSettling } from "./goOn";
import { useMockup } from "./Mockup";

const NO_QUEUE: QueueItem[] = [];
const OPEN_KEY = "valk.sessionWork.open";

function keptOpen(): boolean {
  try {
    return localStorage.getItem(OPEN_KEY) === "1";
  } catch {
    return false;
  }
}

function keepOpen(open: boolean) {
  try {
    localStorage.setItem(OPEN_KEY, open ? "1" : "0");
  } catch {
    // A private window: it just won't be remembered.
  }
}

const done = (i: Item) => i.status === "shipped" || i.status === "dropped";

/** The prompt on its screen, where the catch-up answers it (#762): the options that do in
 * one press, out of all of them. `question`: in full, where the page doesn't show it. */
export interface Prompt {
  options: Choice[];
  all: Choice[];
  question: string | null;
}

/** What's left of a session's work, under its title (#346): one line saying the
 * item it's on and how much is left, which opens to the required and related
 * items, each with its state. While the session waits on you, its catch-up takes
 * that line's place (#761). Nothing when the session has no work to show.
 * Another host's session shows its own host's backlog (#507). */
export function SessionWork({ session, host = HOME, prompt }: { session: number; host?: string; prompt?: Prompt }) {
  const items = useApp((s) => itemsOn(s, host));
  const sessions = useApp((s) => sessionsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const queue = useApp((s) => (host === HOME ? s.queue : (s.hosts[host]?.queue ?? NO_QUEUE)));
  const flags = useMemo(() => flagsIn(queue), [queue]);
  const work = useMemo(() => sessionWork(items, boot, session), [items, boot, session]);
  const info = sessions.find((s) => s.id === session);
  const moves = useApp((s) => movesOn(s, host));
  const phase = useCatchUp(info, host);
  const known = phase && info ? catchUp(info, work.item, items, moves, flags.get(session)) : null;
  if (known && phase === "asks" && prompt?.question) known.asks = prompt.question;
  const telling = useTelling(info, host);
  // Only an item under way has a place in Flow. Its pull request's checks don't change that.
  const flowing = useMemo(
    () => !!work.item && inFlow(work.item, { items, sessions, boot, flags, prs: [], now: Date.now() }),
    [work, items, sessions, boot, flags],
  );
  const [open, setOpen] = useState(keptOpen);
  const list = useRef<HTMLUListElement>(null);
  const hasWork = !!work.item || work.rows.length > 0;
  // With nothing known of it, there's nothing to remind you of.
  const said = known && (hasWork || phase === "answered" || Object.values(known).some(Boolean)) ? known : null;
  if (!hasWork && !said && !telling) return null;

  const toggle = () => {
    keepOpen(!open);
    setOpen(!open);
  };
  // Each page this leads to has its way back here (#752).
  const lead = (hash: string) =>
    leadTo(hash, { hash: location.hash, label: info?.name ?? `Session ${session}`, section: info?.kind === "chat" ? "chat" : "inbox", direct: true });
  const openItem = (item: Item) => lead(itemHash(item.id, host));
  // Flow and Features show the picked machine's work.
  const openFeature = (item: Item) => {
    pickHost(host);
    lead(featureHash(item.id));
  };
  const seeInFlow = (item: Item) => {
    pickHost(host);
    useApp.setState({ focusFlow: { item: item.id, session } });
    lead(HASH.flow);
  };
  const left = workLeft(work);
  const clear = left === 0 && (!work.item || done(work.item));
  const head = work.item && !said ? workState(work.item, items, sessions, boot, flags) : null;
  const stage = said && info ? (onItem(info, { items, sessions, boot, flags, prs: [], now: 0 })?.stage ?? null) : null;

  // j/k move down the rows, Enter opens one (a button's own), Esc folds it up.
  const keys = (e: KeyboardEvent<HTMLUListElement>) => {
    const rows = [...(list.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    const at = rows.indexOf(document.activeElement as HTMLButtonElement);
    const go = (n: number) => rows[Math.max(0, Math.min(rows.length - 1, n))]?.focus();
    if (e.key === "j" || e.key === "ArrowDown") go(at + 1);
    else if (e.key === "k" || e.key === "ArrowUp") go(at - 1);
    else if (e.key === "Escape") {
      toggle();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <section className={`work ${said ? "catch-up" : ""}`} aria-label={said ? "What this session was about" : "Work in this session"}>
      {hasWork && <div className="work-line">
        <button className="work-head" aria-expanded={open} onClick={toggle}>
          {work.item ? (
            <>
              <span className="work-no">#{work.item.number}</span>
              <span className="work-title">{work.item.title}</span>
              {head && <span className={`work-state state-${head.state}`}>{head.word}</span>}
            </>
          ) : (
            <span className="work-title">Filed in this session</span>
          )}
          {!said && <span className={`work-tally ${clear ? "state-review_ready" : ""}`}>{workTally(work)}</span>}
          {stage !== null && <StageBar stage={stage} />}
          <span className="work-caret" aria-hidden>
            {open ? "▾" : "▸"}
          </span>
        </button>
        {flowing && (!said || open) && (
          <button className="ghost work-flow" onClick={() => seeInFlow(work.item!)}>
            See in Flow
          </button>
        )}
      </div>}
      {said && phase && info && (
        <CatchUp said={said} answered={phase === "answered"} paused={info.stand === "paused"} full={!!prompt?.question}>
          {phase === "asks" ? { info, host, item: work.item, moves, prompt, lead } : null}
        </CatchUp>
      )}
      {telling && (
        <p className={`catch-told ${telling.why ? "state-blocked" : ""}`} role={telling.why ? "alert" : "status"}>
          {telling.why ?? "Telling its agent…"}
        </p>
      )}
      {info && <CloseOutBar key={info.id} session={info} host={host} />}
      {open && (
        <ul className="work-rows" ref={list} onKeyDown={keys}>
          {work.parent && (
            <li>
              <button className="work-row" onClick={() => openFeature(work.parent!)}>
                <span className="work-role">part of</span>
                <span className="work-no">#{work.parent.number}</span>
                <span className="work-title">{work.parent.title}</span>
                <span className="work-state">
                  {pieceCount(work.parent, items)}
                </span>
              </button>
            </li>
          )}
          {work.rows.map(({ role, item }) => {
            const st = workState(item, items, sessions, boot, flags);
            return (
              <li key={item.id}>
                <button className={`work-row ${done(item) ? "done" : ""}`} onClick={() => openItem(item)}>
                  <span className="work-role">{role}</span>
                  <span className="work-no">#{item.number}</span>
                  <span className="work-title">{item.title}</span>
                  <span className={`work-state state-${st.state}`}>{st.word}</span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

/** Whether session `info` waits on you, or you answered it and its agent went back to
 * work: that stays until you leave, or it stops again. Any other way it stopped waiting,
 * there's nothing to say. */
function useCatchUp(info: SessionInfo | undefined, host: string): "asks" | "answered" | null {
  const waiting = !!info && waits(info);
  const working = !!info && info.exited === null && atIt(info);
  const key = sessionKey(info?.id ?? 0, host);
  // Since when it has waited here; null once it doesn't.
  const since = useRef<number | null>(null);
  const [answered, setAnswered] = useState(false);
  // Before it's painted, so the rows never blink out between the two.
  useLayoutEffect(() => {
    if (waiting) {
      since.current ??= Date.now();
      setAnswered(false);
      return;
    }
    const { replied } = useApp.getState();
    const yours = since.current !== null && replied?.key === key && replied.at >= since.current;
    since.current = null;
    setAnswered((was) => working && (was || yours));
  }, [waiting, working, key]);
  return waiting ? "asks" : answered && working ? "answered" : null;
}

/** What its agent is being told of your answer, or why it wasn't (#762). That goes once
 * the session moves on. */
function useTelling(info: SessionInfo | undefined, host: string) {
  const telling = useApp((s) => s.telling);
  const mine = info && telling?.key === sessionKey(info.id, host) ? telling : null;
  const seq = info?.status.seq ?? null;
  // Its status as it was told that it failed.
  const at = useRef<{ of: typeof mine; seq: number | null }>({ of: null, seq: null });
  if (at.current.of !== mine) at.current = { of: mine, seq };
  return mine?.why && at.current.seq !== seq ? null : mine;
}

/** What a catch-up's buttons answer. */
interface Asking {
  info: SessionInfo;
  host: string;
  item: Item | null;
  moves: Move[];
  prompt?: Prompt;
  lead: (hash: string) => void;
}

/** What the session was about, under its item (#761), its answers (#762), and the way to
 * the next one. `full`: the question is all of it, and scrolls. */
function CatchUp({ said, answered, paused, full, children: asking }: { said: Said; answered: boolean; paused: boolean; full: boolean; children: Asking | null }) {
  const asked = said.asks ?? said.stopped;
  return (
    <>
      <dl className="catch-rows">
        {said.soFar && <Row label="So far">{said.soFar}</Row>}
        {answered ? (
          <Row label="Answered" tone="state-working">
            {paused ? "Its agent goes on when its limit is over" : "Its agent is working again"}
          </Row>
        ) : (
          asked && (
            <Row label={said.asks ? "Asks you" : "Stopped"} tone={`${said.asks ? "state-needs_input" : "state-blocked"} ${full ? "catch-full" : ""}`}>
              {asked}
            </Row>
          )
        )}
        {said.frees && <Row label="Frees up">{said.frees}</Row>}
      </dl>
      {asking ? <Answers {...asking} /> : <Next answered={answered} />}
    </>
  );
}

/** The one thing of the session's that a button answers here: the prompt it's at, else
 * what's asked on its card (#745), which has its own, else a mockup, else a merge. */
function Answers({ info, host, item, moves, prompt, lead }: Asking) {
  if (prompt?.options.length) return <PromptAnswers info={info} host={host} item={item} prompt={prompt} />;
  if (atPrompt(info) || asksIn(moves, info.id, host).length) return <Next />;
  const mockup = mockupHere(item);
  if (mockup) return <MockupAnswer key={mockup.id} item={mockup} host={host} session={info.id} />;
  // The review run reads this machine's pull requests.
  const pr = host === HOME ? mergeIn(moves, info.id) : null;
  return (
    <Next>
      {pr && (
        <button className="primary" onClick={() => lead(runHash(pr))}>
          Open review run
        </button>
      )}
    </Next>
  );
}

function PromptAnswers({ info, host, item, prompt }: { info: SessionInfo; host: string; item: Item | null; prompt: Prompt }) {
  const { on } = useContext(UpNextContext);
  const settling = useSettling();
  const [busy, setBusy] = useState(false);
  const key = sessionKey(info.id, host);
  const sent = useApp((s) => answeringLabel(s.answering[key], prompt.all, info.status.seq));
  const press = async (c: Choice) => {
    const from = location.hash;
    setBusy(true);
    useApp.setState({ telling: { key } });
    const came = await answerThrough(info.id, prompt.all, c, host);
    setBusy(false);
    const here = location.hash === from;
    const lost = "Your answer didn't go through: the same question is still there.";
    if (useApp.getState().telling?.key === key) useApp.setState({ telling: came === "lost" ? { key, why: lost } : null });
    const who = item ? `#${item.number}` : info.name;
    if (came === "lost") {
      if (!here) toast(`${who}: ${lost}`);
    } else if (came === "more") useApp.setState({ landed: Date.now() });
    else if (here) on(`Told ${who}: ${c.label}`);
  };
  return (
    <Next busy={busy}>
      {prompt.options.map((c, i) => (
        <button
          key={`${i}${c.label}`}
          className={`${i === 0 && !isNegative(c.label) ? "primary" : "catch-choice"} ${sent === c.label ? "sent" : ""}`}
          disabled={busy || settling || sent !== null}
          onClick={() => void press(c)}
        >
          {c.label}
        </button>
      ))}
    </Next>
  );
}

/** Opened first (#734): only then can it be approved. */
function MockupAnswer({ item, host, session }: { item: Item; host: string; session: number }) {
  const [open, setOpen] = useState(false);
  const settling = useSettling();
  const mockup = useMockup(item, host, session);
  return (
    <>
      {open && mockup.section && <div className="catch-mockup">{mockup.section}</div>}
      <Next>
        {open ? (
          <>
            {mockup.primary}
            {mockup.second}
          </>
        ) : (
          mockup.section && (
            <button className="primary" disabled={settling} onClick={() => setOpen(true)}>
              View mockups
            </button>
          )
        )}
      </Next>
    </>
  );
}

/** The answers, then the way past this one, and who comes after it. */
function Next({ answered = false, busy = false, children }: { answered?: boolean; busy?: boolean; children?: ReactNode }) {
  const { to, go } = useContext(UpNextContext);
  const settling = useSettling();
  const named = useApp((s) => {
    if (typeof to !== "number") return null;
    const item = sessionWork(s.items, s.boot, to).item;
    const name = s.sessions.find((x) => x.id === to)?.name ?? `Session ${to}`;
    return item ? `#${item.number} ${item.title}` : name;
  });
  const onward = to !== null && !(answered && to === "end");
  if (!onward && !children) return null;
  return (
    <div className="catch-next">
      {children}
      {onward && (
        <>
          <button className={answered ? "primary" : "ghost"} disabled={busy || settling} onClick={go}>
            {answered ? `Next: ${named?.match(/^#\d+/)?.[0] ?? named}` : "Skip"}
          </button>
          <span className="catch-then">{named === null ? "Last one" : `Then ${named}`}</span>
        </>
      )}
    </div>
  );
}

function Row({ label, tone, children }: { label: string; tone?: string; children: string }) {
  return (
    <div className="catch-row">
      <dt>{label}</dt>
      <dd className={tone ? `catch-asks ${tone}`.trim() : undefined}>{children}</dd>
    </div>
  );
}

/** How far its item is, as Home's rows have it (#751). */
function StageBar({ stage }: { stage: number }) {
  return (
    <span className="row-stage catch-stage" role="img" aria-label={`${STAGES[stage]}, stage ${stage + 1} of ${STAGES.length}`}>
      {STAGES.map((s, i) => (
        <span key={s} className={i <= stage ? "on" : ""} />
      ))}
    </span>
  );
}

/** `1 of 3 done`: the parent's pieces shipped or dropped, of how many. */
function pieceCount(parent: Item, items: Item[]): string {
  const all = items.filter((i) => i.parent === parent.id);
  return `${all.filter(done).length} of ${all.length} done`;
}

/** Close-out (backlog #362): once the session's work is clean and nothing is on
 * you, what closing it leaves. All clear closes in one tap, and its shipped
 * items' clean worktrees go too; with pieces left, go on to the next one,
 * return its item to the backlog, or close anyway (a second tap). */
function CloseOutBar({ session, host }: { session: SessionInfo; host: string }) {
  const offer = offered(session.status.state, session.work);
  const origin = useOrigin();
  const [sure, setSure] = useState(false);
  const [busy, setBusy] = useState(false);
  if (!offer) return null;
  const run = (act: CloseAct) => {
    setBusy(true);
    void closeOut(session.id, act, host).then((ok) => {
      setBusy(false);
      if (ok && act !== "continue") leaveClosed(origin);
    });
  };
  if (offer.kind === "clear") {
    return (
      <div className="closeout">
        <span className="closeout-say state-review_ready">Nothing left</span>
        <button className="primary" disabled={busy} onClick={() => run("close")}>
          Close
        </button>
      </div>
    );
  }
  const named = offer.left
    .slice(0, 3)
    .map((n) => `#${n}`)
    .join(" ");
  const more = offer.left.length > 3 ? ` +${offer.left.length - 3}` : "";
  return (
    <div className="closeout">
      <span className="closeout-say">
        {offer.left.length} left: {named}
        {more}
      </span>
      {offer.next != null && (
        <button className="primary" disabled={busy} onClick={() => run("continue")}>
          Continue #{offer.next}
        </button>
      )}
      {offer.back != null && (
        <button className="ghost" disabled={busy} onClick={() => run("return")}>
          Return to backlog
        </button>
      )}
      <button
        className="ghost danger"
        disabled={busy}
        onClick={() => (sure ? run("close") : setSure(true))}
        onBlur={() => setSure(false)}
      >
        {sure ? "Tap again to close" : "Close anyway"}
      </button>
    </div>
  );
}
