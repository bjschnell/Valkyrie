import { closeOut as offered, wrapShown } from "../lib/wrap";
import { HASH } from "../lib/routes";
import { HomeTabs } from "./Nav";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type HTMLAttributes } from "react";
import {
  stateLabel,
  program,
  type Conflict,
  type Item,
  type QueueItem,
  type SessionInfo,
} from "../proto";
import { allowRows, choiceTone, weakSummary } from "../lib/choices";
import { answeringLabel } from "../lib/answering";
import { age } from "../lib/time";
import { resetsAt } from "../lib/paused";
import { heldNote } from "../lib/quota";
import { answer, answerAll, closeOut, findSession, kill, moveSession, openOrchestrator, refreshUnreadDocs, setWatch, takeStep, useApp } from "../store";
import { stepChoices } from "../lib/step";
import { useLook } from "../lib/theme";
import { Chevron, Eye, Gear, Grip, Plus } from "./icons";
import { useDesktop, useWide } from "./Terminal";
import { Composer, focusComposer, ReadyList } from "./Composer";
import { base } from "../lib/backlog";
import { flagsIn, STAGES } from "../lib/flow";
import { lit, standing } from "../lib/stand";
import { onItem } from "../lib/tiles";
import { ConnectionPill, StateIcon } from "./bits";
import { EmptyState } from "./states";
import { EntryRow, isBatch, isMove, isRecord, MoveRow, openFailed, openMove, RecordRow, triage, useAttention } from "./Attention";
import { holdingUp, needsBlocks, needsCount, sessionKind, sessionRows } from "../lib/attention";
import { NotifyHint } from "./Notify";
import { QuotaMeter } from "./Quota";
import { Backdrop } from "./Backdrop";
import { Mark, Wordmark } from "./Logo";
import { usePageKeys } from "../lib/pageKeys";
import { TutorButton } from "./Tutor";
import { OrchestratorRow, useOrchestratorRuns } from "./Orchestrator";
import { ReportRow } from "./Reports";
import { inboxReports, reportHash } from "../lib/reports";
import { inInbox, runLabel } from "../lib/runs";
import { MAX_INDENT, rowMoves } from "../lib/sessionOrder";
import { useReorder } from "../lib/useReorder";
import { HOME, sessionHash, sessionKey } from "../lib/fleet";
import { HostTag, openPairing, PairRow, useUnpaired } from "./Connections";

const go = (id: number, host: string = HOME) => {
  location.hash = sessionHash(id, host);
};

const rowSlot = (key: string) => document.querySelector<HTMLElement>(`.row-slot[data-session="${key}"]`);

/** Home: who needs you, with the answers right on the card, then every session.
 * `home`: the pane beside it shows the home composer (#275). */
export function Inbox({
  beside,
  pane,
  home = false,
  run = false,
}: {
  /** The session open beside the list, by `sessionKey`: another host's too. */
  beside?: string | null;
  pane?: string | null;
  home?: boolean;
  run?: boolean;
} = {}) {
  const sessions = useApp((s) => s.sessions);
  // Chats have a section of their own (#452), and personal job runs are there
  // too (#529): never a row here.
  const work = useMemo(() => sessions.filter(inInbox), [sessions]);
  const hosts = useApp((s) => s.hosts);
  const status = useApp((s) => s.status);
  useEffect(() => {
    if (status !== "open") return;
    void refreshUnreadDocs();
    const every = setInterval(() => void refreshUnreadDocs(), 60_000);
    return () => clearInterval(every);
  }, [status]);
  const look = useLook();
  const desktop = useDesktop();
  // With a pane beside the list, New session is a row of it and opens the composer there.
  const wide = useWide();
  const working = work.filter(
    (s) => s.exited === null && s.status.state === "working",
  ).length;
  const [sel, setSel] = useState(-1);
  // The record tapped open in Needs you; a picked one is open too.
  const [opened, setOpened] = useState<string | null>(null);
  // The batch showing its list there (#687). One left in it stays a list.
  const [listed, setListed] = useState<string | null>(null);
  // The one row swiped open to show its Close button.
  const [swiped, setSwiped] = useState<string | null>(null);
  // Everything waiting on you, drawn in its own order (#402): a low disk, then
  // sessions (Ask, Stuck) as cards and the moves a finished session's work leaves
  // (#359), those that hold other work up first (#758), then records (Decide, Filed), and offers to start, which are drawn
  // but not counted (#687). Sessions lists every session in tab
  // order whatever its state, the waiting ones too, so its rows never move and
  // its count never drops when one asks (#387). A row keeps its number, which
  // Alt+digit goes to.
  const needs = useAttention();
  const count = needsCount(needs);
  const records = needs.filter(isRecord);
  const moves = needs.filter(isMove);
  // Other hosts' sessions follow home's, each tagged.
  const layouts = useApp((s) => s.layouts);
  const rows = sessionRows(
    sessions,
    layouts,
    Object.entries(hosts)
      .filter(([, h]) => h.status === "open")
      .map(([host, h]) => ({ host, sessions: h.sessions, layouts: h.layouts })),
    inInbox,
  );
  // The item each row's agent is on, and its stage (#751).
  const items = useApp((s) => s.items);
  const boot = useApp((s) => s.boot);
  const queue = useApp((s) => s.queue);
  const onItems = useMemo(() => {
    const of = (host: string, list: SessionInfo[], items: Item[], boot: number, queue: QueueItem[]) => {
      const seen = { items, sessions: list, boot, flags: flagsIn(queue), prs: [], now: 0 };
      return list.flatMap((s) => {
        const on = inInbox(s) && onItem(s, seen);
        return on ? [[sessionKey(s.id, host), on] as const] : [];
      });
    };
    return new Map([
      ...of(HOME, sessions, items, boot, queue),
      ...Object.entries(hosts).flatMap(([host, h]) => (h.status === "open" ? of(host, h.sessions, h.items, h.boot, h.queue) : [])),
    ]);
  }, [sessions, items, boot, queue, hosts]);
  // Numbers repeat across repositories: with several in the list, each says its own.
  const severalRepos = new Set([...onItems.values()].map(({ item }) => base(item.project ?? ""))).size > 1;
  // Unattended runs' reports (#450): beside Needs you, never in it or its
  // count, but for a job's failed run that waits there (#527).
  // Other hosts' follow by age among home's, each tagged (#503).
  const homeReports = useApp((s) => s.reports);
  const reports = inboxReports(
    homeReports,
    Object.entries(hosts)
      .filter(([, h]) => h.status === "open")
      .map(([host, h]) => ({ host, reports: h.reports })),
  );
  // What j/k move through, in the order they're drawn: what waits, by its key
  // (`s<id>` for a waiting session's card), an open batch's list after its row,
  // `new` for New session, `orchestrator` for the row that starts it, `p<id>` for a report (`p<id>@box`
  // for another host's), `r<id>` for a row under Sessions, `u<host>` for a host
  // to pair (#554): under Needs you, never in its count.
  const unpaired = useUnpaired();
  // Offered while none runs (#584); running, it's a row under Sessions.
  const orchestrator = useOrchestratorRuns() === false;
  const order = [
    ...needs.flatMap((a) => (isBatch(a) && listed === a.key ? [a.key, ...a.list.map((e) => e.key)] : [a.key])),
    ...unpaired.map((h) => `u${h}`),
    ...(wide ? ["new"] : []),
    ...(orchestrator ? ["orchestrator"] : []),
    ...reports.map(({ r, host }) => `p${sessionKey(r.id, host)}`),
    ...rows.map(({ s, host }) => `r${sessionKey(s.id, host)}`),
  ];
  const selected = order[sel] ?? null;

  // n starts a session; j/k pick a card or row, Enter opens it (or a record's
  // card), Esc closes that, r reviews a session's changes, b opens the backlog,
  // d the decisions, `,` opens settings.
  const pick = (i: number) => {
    const next = Math.max(0, Math.min(order.length - 1, i));
    setSel(next);
    document.querySelectorAll<HTMLElement>("[data-pick]")[next]?.scrollIntoView({ block: "nearest" });
  };
  // `s12`, `r12@box`: a session and its host.
  const sessionOf = (key: string | null) => {
    const m = key ? /^[sr](\d+)(?:@(.+))?$/.exec(key) : null;
    return m ? { id: Number(m[1]), host: m[2] ?? HOME } : null;
  };
  // Reordering Sessions (#638): each host's among themselves, a split tab's rows as
  // one, by its first, and those an agent started among each other (#668).
  const movable = useMemo(() => {
    const on = (host: string, list: SessionInfo[], splits: typeof layouts) => [...rowMoves(list, splits, inInbox, (id) => sessionKey(id, host))];
    return new Map([...on(HOME, sessions, layouts), ...Object.entries(hosts).flatMap(([host, h]) => on(host, h.sessions, h.layouts))]);
  }, [sessions, layouts, hosts]);
  // The cursor stays on the row it was on, wherever that is now.
  const [follow, setFollow] = useState<{ key: string; scroll: boolean } | null>(null);
  useLayoutEffect(() => {
    if (!follow) return;
    setFollow(null);
    const i = order.indexOf(follow.key);
    if (i < 0) return;
    if (follow.scroll) pick(i);
    else setSel(i);
  }, [follow]);
  const moveRow = (key: string, over: string, scroll: boolean) => {
    const [from, to] = [sessionOf(`r${key}`), sessionOf(`r${over}`)];
    if (!from || !to || key === over) return;
    if (selected !== null) setFollow({ key: selected, scroll });
    void moveSession(from.id, to.id, from.host);
  };
  const { mark, grip } = useReorder(rowSlot, (key: string, to, among) => moveRow(key, among[to].id, false));
  // Only a row under Sessions: a card in Needs you isn't in this order.
  const step = (by: 1 | -1) => {
    const at = selected?.startsWith("r") ? movable.get(selected.slice(1)) : undefined;
    if (!at) return;
    const to = at.among[at.among.findIndex((r) => r.id === at.id) + by];
    if (to) moveRow(at.id, to.id, true);
  };
  // A batch's list opens and closes under its row; the pick keeps its place, or
  // goes back to the row from inside a list that closes.
  const toggleList = (key: string) => {
    const inside = needs.some((a) => isBatch(a) && a.key === listed && a.list.some((e) => e.key === selected));
    if (selected !== null) setFollow({ key: inside ? listed! : selected, scroll: false });
    setOpened(null);
    setListed(listed === key ? null : key);
  };
  const toggleCard = (key: string) => setOpened((was) => (was === key ? null : key));
  const open = () => {
    if (selected === "new") return void (location.hash = "#/new");
    if (selected === "orchestrator") return void openOrchestrator();
    const toPair = unpaired.find((h) => selected === `u${h}`);
    if (toPair) return openPairing(toPair);
    const at = sessionOf(selected);
    if (at !== null) return go(at.id, at.host);
    const move = moves.find((m) => m.key === selected);
    if (move) return openMove(move.move, move.host);
    const report = reports.find(({ r, host }) => selected === `p${sessionKey(r.id, host)}`);
    if (report) return void (location.hash = reportHash(report.r.id, report.host));
    const rec = records.find((r) => r.key === selected);
    if (rec?.kind === "filed") triage(rec);
    else if (rec?.kind === "failed") openFailed(rec);
    else if (rec && isBatch(rec) && rec.list.length > 1) {
      if (listed !== rec.key) toggleList(rec.key);
    } else if (selected !== null) setOpened(selected);
  };
  // Esc puts nothing back in the pane: the composer, with the keys still the list's.
  const close = () => {
    setOpened(null);
    setListed(null);
    setSel(-1);
    if (wide && opened === null && listed === null && location.hash !== "#/new") location.hash = "#/new";
  };
  // n is the composer beside the list, or the launcher without the room for one.
  const compose = () => {
    if (!wide) return void (location.hash = "#/new");
    // Already showing: just the keyboard. Otherwise it takes it once it's drawn.
    if (home) return focusComposer();
    focusComposer();
    location.hash = "#/new";
  };
  const to = (hash: string) => () => (location.hash = hash);
  // A phone at inbox zero pins the composer over the tab bar; with anything
  // waiting only the + shows (#275).
  const phoneHome = !wide && !desktop && count === 0;
  // Beside an open session, the keys are that session's.
  usePageKeys(
    "inbox",
    {
      n: compose,
      b: to("#/backlog"),
      d: to(HASH.memory),
      a: to(HASH.history),
      h: to(HASH.history),
      s: to(HASH.supervisor),
      O: () => void openOrchestrator(),
      "/": () => (home ? focusComposer() : (location.hash = HASH.search)),
      ",": to("#/settings"),
      j: () => pick(sel + 1),
      k: () => pick(sel - 1),
      Enter: open,
      o: open,
      Escape: close,
      "<": () => step(-1),
      ">": () => step(1),
      r: () => {
        const at = sessionOf(selected);
        if (at) location.hash = sessionHash(at.id, at.host, true);
      },
      f: () => {
        const at = sessionOf(selected);
        const s = at ? findSession(useApp.getState(), at.id, at.host) : undefined;
        if (at && s) void setWatch(s.id, s.board == null, at.host);
      },
      F: to(HASH.watch),
    },
    // The review run beside the list has the keys too (#365).
    { off: beside != null || run },
  );

  const row = ({ s, n, host, depth }: (typeof rows)[number]) => {
    const key = sessionKey(s.id, host);
    const moves = movable.get(key);
    return (
      <SessionRow
        key={key}
        s={s}
        n={n}
        host={host}
        depth={depth}
        on={onItems.get(key)}
        named={severalRepos}
        starter={depth ? rows.find((r) => r.host === host && r.s.id === s.started_by)?.s.name : undefined}
        picked={selected === `r${key}`}
        current={beside === key}
        // A split tab's rows lift together, with what its agents started.
        mark={moves?.lifted.some((id) => mark(id) === "lifted") ? "lifted" : mark(key)}
        grip={moves && moves.among.length > 0 ? grip(moves.id, moves.among) : undefined}
        swiped={swiped === key}
        onSwipe={(open) => setSwiped((was) => (open ? key : was === key ? null : was))}
      />
    );
  };

  return (
    <div className="page">
      <Backdrop look={look} />
      <header className="topbar">
        <h1 className="sr-only">Sessions</h1>
        <div className="brand">
          <Mark size={26} />
          <Wordmark />
        </div>
        <ConnectionPill />
        <button
          className="icon-btn"
          aria-label="New session"
          onClick={() => (location.hash = "#/new")}
        >
          <Plus />
        </button>
        {/* A desktop has Settings at the foot of its rail; a phone's tab bar is the four sections. */}
        {!desktop && (
          <button className="icon-btn" aria-label="Settings" onClick={() => (location.hash = HASH.settings)}>
            <Gear />
          </button>
        )}
      </header>
      <HomeTabs at={HASH.inbox} />

      <main className={`inbox ${phoneHome ? "with-composer" : ""}`}>
        <section>
          <h2 className="section-title">
            Needs you <span className="count">{count}</span>
          </h2>
          <AllowAll />
          {count === 0 && (
            <div className="calm">
              <div className="calm-mark">✓</div>
              <div className="calm-title">All clear</div>
              <div className="calm-sub">
                {working
                  ? `${working} working · nothing needs you`
                  : "Nothing needs you"}
              </div>
              {work.length === 0 && (
                <div className="calm-tutor">
                  New here? <TutorButton label="Start the tutor" />
                </div>
              )}
            </div>
          )}
          {needsBlocks(needs).map((b) =>
            b.kind === "cards" ? (
              <div className="cards" key={`cards-${b.list[0].key}`}>
                {b.list.map(({ item, host, key }) => (
                  <QueueCard
                    key={key}
                    item={item}
                    host={host}
                    info={(host === HOME ? sessions : hosts[host]?.sessions)?.find((s) => s.id === item.session)}
                    picked={selected === key}
                    current={beside === sessionKey(item.session, host)}
                  />
                ))}
              </div>
            ) : b.kind === "moves" ? (
              <div className="list attn-records" key={`moves-${b.list[0].key}`}>
                {b.list.map((a) => (
                  <MoveRow key={a.key} a={a} picked={selected === a.key} />
                ))}
              </div>
            ) : (
              <div className="list attn-records" key={`records-${b.list[0].key}`}>
                {b.list.map((a) => (
                  <RecordRow
                    key={a.key}
                    a={a}
                    picked={selected === a.key}
                    open={opened === a.key}
                    current={pane === a.key}
                    onToggle={() => (isBatch(a) && (a.list.length > 1 || listed === a.key) ? toggleList(a.key) : toggleCard(a.key))}
                    list={
                      isBatch(a) &&
                      listed === a.key &&
                      a.list.map((e, i) => (
                        <EntryRow
                          key={e.key}
                          e={e}
                          picked={selected === e.key}
                          open={opened === e.key}
                          // The pane shows a batch's oldest.
                          current={pane === a.key && i === 0}
                          onToggle={() => toggleCard(e.key)}
                        />
                      ))
                    }
                  />
                ))}
              </div>
            ),
          )}
          {unpaired.length > 0 && (
            <div className="list pair-rows">
              {unpaired.map((h) => (
                <PairRow key={h} host={h} picked={selected === `u${h}`} />
              ))}
            </div>
          )}
        </section>

        {wide && (
          <div className={`row-slot new-row-slot ${selected === "new" ? "picked" : ""}`} data-pick>
            <button
              className={`row new-row ${selected === "new" ? "picked" : ""} ${home ? "current" : ""}`}
              aria-current={home || undefined}
              onClick={() => (location.hash = "#/new")}
            >
              <Plus />
              <span className="row-main">
                <span className="row-name">New session</span>
              </span>
              <kbd className="new-row-key">n</kbd>
            </button>
          </div>
        )}
        {orchestrator && <OrchestratorRow picked={selected === "orchestrator"} keyed={wide} />}

        {reports.length > 0 && (
          <section>
            <h2 className="section-title">
              Reports <span className="count">{reports.length}</span>
            </h2>
            <div className="list">
              {reports.map(({ r, host }) => {
                const key = `p${sessionKey(r.id, host)}`;
                return <ReportRow key={key} r={r} host={host} picked={selected === key} />;
              })}
            </div>
          </section>
        )}

        {phoneHome && <ReadyList compact />}

        <div className="quiet">
          <QuotaMeter quiet />
          <NotifyHint />
        </div>

        {(rows.length > 0 || work.length === 0) && (
          <section>
            <h2 className="section-title">
              Sessions <span className="count">{rows.length}</span>
            </h2>
            <div className="list">
              {rows.map(row)}
              {work.length === 0 && (
                <EmptyState
                  title="No sessions yet"
                  hint="Start an agent in a repository and it shows up here."
                  action={{ label: "New session", run: () => (location.hash = "#/new") }}
                />
              )}
            </div>
          </section>
        )}
      </main>
      {phoneHome && <Composer phone />}
    </div>
  );
}

/**
 * Several prompts waiting at once, each with a plain yes: allow them in one go,
 * after seeing what each one is. Only the first choice, and only when it is a
 * plain yes, never "don't ask again" (see `plainYes`).
 */
function AllowAll() {
  const queue = useApp((s) => s.queue);
  const hosts = useApp((s) => s.hosts);
  const prompts = useApp((s) => s.prompts);
  const [open, setOpen] = useState(false);
  const [skip, setSkip] = useState<Set<string>>(new Set());
  // Every connected host's prompts too, each answered on its own host (#507).
  const ready = allowRows(
    [
      { host: HOME, queue },
      ...Object.entries(hosts)
        .filter(([, h]) => h.status === "open")
        .map(([host, h]) => ({ host, queue: h.queue })),
    ],
    prompts,
  );
  if (ready.length < 2) return null;
  const chosen = ready.filter((x) => !skip.has(x.key));

  if (!open) {
    return (
      <button className="allow-bar" onClick={() => setOpen(true)}>
        <span>
          <strong>{ready.length} prompts</strong> waiting for a yes
        </span>
        <span className="allow-go">Allow all…</span>
      </button>
    );
  }
  return (
    <div className="allow-panel">
      <div className="allow-title">Allow these?</div>
      {ready.map(({ item, host, key, yes, about }) => (
        <label key={key} className="allow-row">
          <input
            type="checkbox"
            checked={!skip.has(key)}
            onChange={() =>
              setSkip((was) => {
                const next = new Set(was);
                if (next.has(key)) next.delete(key);
                else next.add(key);
                return next;
              })
            }
          />
          <span className="allow-what">
            <span className="allow-name">
              {item.name}
              {host !== HOME && <HostTag host={host} />}
            </span>
            <span className="allow-summary">{about ?? "needs input"}</span>
          </span>
          <span className="allow-choice">{yes.label}</span>
        </label>
      ))}
      <div className="allow-actions">
        <button className="ghost" onClick={() => setOpen(false)}>
          Cancel
        </button>
        <button
          className="primary"
          disabled={chosen.length === 0}
          onClick={() => {
            setOpen(false);
            void answerAll(
              chosen.map((x) => ({
                session: x.item.session,
                choices: x.choices,
                choice: x.yes,
                host: x.host,
              })),
            );
          }}
        >
          Allow {chosen.length}
        </button>
      </div>
    </div>
  );
}

function QueueCard({
  item,
  host,
  info,
  picked,
  current,
}: {
  item: QueueItem;
  /** The session's machine. */
  host: string;
  info?: SessionInfo;
  picked: boolean;
  /** Open in the pane beside the list. */
  current: boolean;
}) {
  const now = useApp((s) => s.now);
  const key = sessionKey(item.session, host);
  const prompt = useApp((s) => s.prompts[key]);
  const sent = useApp((s) => answeringLabel(s.answering[key], prompt?.choices ?? [], item.status.seq));
  const s = item.status;
  // A flagged PR is Stuck whatever the turn did: its dot says so.
  const state = sessionKind(item) === "stuck" && s.state !== "stale" && s.state !== "interrupted" ? "blocked" : s.state;
  const choices = prompt?.choices ?? [];
  return (
    <div
      className={`card-slot ${picked ? "picked" : ""}`}
      data-pick
      data-glide
      style={{ "--vtn": `card-${key.replace("@", "-")}` } as CSSProperties}
    >
      <article className={`card state-${state} ${current ? "current" : ""}`}>
        <button className="card-head" aria-current={current || undefined} onClick={() => go(item.session, host)}>
          <StateIcon state={state} />
          <span className="card-name">{item.name}</span>
          <HostTag host={host} />
          <span className="card-prog">{info ? program(info) : s.agent}</span>
          <span className="card-age">{age(s.since_ms, now)}</span>
        </button>
        <div className="card-state">
          {stateLabel(s.state)}
          {item.holds ? <span className="holding"> · {holdingUp(item.holds)}</span> : null}
          {item.report ? <span className="report"> · {item.report}</span> : null}
        </div>
        {wrapShown(s.state, item.wrap, item.work) ? (
          <p className="card-summary">{wrapShown(s.state, item.wrap, item.work)}</p>
        ) : s.ask === "question" && choices.length > 0 && prompt?.question ? (
          // In full: the daemon's line for it is cut at 160 characters (#585).
          <p className="card-summary asked">{prompt.question}</p>
        ) : weakSummary(s.summary) && prompt?.context ? (
          <p className="card-summary">{prompt.context}</p>
        ) : (
          s.summary && <p className="card-summary">{s.summary}</p>
        )}
        {item.flag && <StepOffer item={item} host={host} />}
        {choices.length > 0 && (
          <div className={`choices ${sent !== null ? "answering" : ""}`} aria-busy={sent !== null}>
            {choices.map((c, i) => (
              <button
                key={i}
                className={`choice ${choiceTone(c.label, i, s.ask)} ${sent === c.label ? "sent" : ""}`}
                disabled={sent !== null}
                onClick={() => void answer(item.session, choices, c, host)}
              >
                {c.n !== undefined && <span className="choice-n">{c.n}</span>}
                {c.label}
              </button>
            ))}
          </div>
        )}
        <div className="card-actions">
          <button className="ghost" onClick={() => go(item.session, host)}>
            Open
          </button>
          {s.state === "review_ready" && (
            <button
              className="ghost"
              onClick={() => (location.hash = sessionHash(item.session, host, true))}
            >
              Review changes
            </button>
          )}
        </div>
      </article>
    </div>
  );
}

/**
 * The supervisor's offer on a flagged session: why it picked its
 * step, and one tap to take it, the other that would fit, or leave the flag.
 */
function StepOffer({ item, host }: { item: QueueItem; host: string }) {
  const [busy, setBusy] = useState(false);
  const flag = item.flag!;
  const choices = stepChoices(flag);
  if (choices.length === 0)
    return flag.working ? (
      <p className="step-why">Working out what to offer…</p>
    ) : null;
  return (
    <div className="step-offer">
      <p className="step-why">
        <span className="step-label">Supervisor:</span> {flag.step!.why}
      </p>
      {flag.step!.held && <p className="step-why">{heldNote(flag.step!.held)}</p>}
      {flag.conflict ? <ConflictSides conflict={flag.conflict} /> : null}
      <div className="step-actions">
        {choices.map((c) => (
          <button
            key={c.action}
            className={c.primary ? "primary" : "ghost"}
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              await takeStep(item.session, flag.seq, c.action, host);
              setBusy(false);
            }}
          >
            {c.label}
          </button>
        ))}
      </div>
    </div>
  );
}

/**
 * Two agents' versions of the lines they conflict on, side by side (backlog
 * #350): the owner's first.
 */
function ConflictSides({ conflict }: { conflict: Conflict }) {
  return (
    <div className="conflict">
      <p className="conflict-file">
        Conflict in <code>{conflict.file}</code>
      </p>
      <div className="conflict-sides">
        {conflict.sides.map((s) => (
          <div key={s.session} className="conflict-side">
            <p className="conflict-who">
              #{s.session} {s.name}
              {s.session === conflict.owner ? " · owner" : ""}
              {s.lines ? ` · ${s.lines}` : ""}
            </p>
            <pre>{s.text || "(removed, or not kept)"}</pre>
          </div>
        ))}
      </div>
    </div>
  );
}

/** How far a row slides to show its Close button. */
const REVEAL = 88;

/** A row's item (#751): how far it is as a bar, and its number, in the place of the
 * agent's name and state, which a screen reader still hears (the state from the dot).
 * The stage is in words only on a row that says nothing else (`quiet`). */
function OnItem({ item, stage, named, program, quiet }: { item: Item; stage: number | null; named: boolean; program: string; quiet: boolean }) {
  return (
    <>
      <span className="sr-only">{program} · </span>
      {stage !== null && (
        <span className="row-stage" aria-hidden>
          {STAGES.map((s, i) => (
            <span key={s} className={i <= stage ? "on" : ""} />
          ))}
        </span>
      )}
      {named && item.project && <span className="row-repo">{base(item.project)}</span>}#{item.number}
      {stage !== null && (
        <>
          <span className="sr-only">
            {" "}· {STAGES[stage]}, stage {stage + 1} of {STAGES.length}
          </span>
          {quiet && <span aria-hidden> · {STAGES[stage]}</span>}
        </>
      )}
    </>
  );
}

/**
 * A session in the list. Swiped left on a touch screen it shows Close, which
 * ends the session; tapping the row again slides it back.
 */
function SessionRow({
  s,
  n,
  picked,
  current,
  swiped,
  onSwipe,
  host,
  depth,
  on,
  named,
  starter,
  mark,
  grip,
}: {
  s: SessionInfo;
  n: number;
  /** The session's machine. */
  host: string;
  /** How many sessions it's under: an agent there started it (#668). */
  depth: number;
  /** The backlog item it's on, and its place in `STAGES`: null for a feature it drives. */
  on?: { item: Item; stage: number | null };
  /** Its item's number needs its repository. */
  named: boolean;
  /** The name of the one it's under. */
  starter?: string;
  picked: boolean;
  /** Open in the pane beside the list. */
  current: boolean;
  swiped: boolean;
  onSwipe: (open: boolean) => void;
  /** What a drag has to say about this row: lifted, or where it would land (#638). */
  mark: string;
  /** What it's dragged by; none when there's nowhere to move it. */
  grip?: HTMLAttributes<HTMLElement>;
}) {
  const now = useApp((st) => st.now);
  const queued = useApp((st) => (host === HOME ? st.queue : (st.hosts[host]?.queue ?? [])).some((q) => q.session === s.id));
  const state = s.exited !== null ? "exited" : s.status.state;
  const { look, word } = standing(s);
  const bright = lit(s, queued);
  const resets = resetsAt(s.status, now);
  const said = wrapShown(s.status.state, s.wrap, s.work) ?? s.status.summary;
  const pausedTill = resets && state === "paused" ? resets : null;
  // Where the row is while a finger drags it; null when it rests.
  const [drag, setDrag] = useState<number | null>(null);
  // Null until the finger has moved far enough to tell a swipe from a scroll.
  const gesture = useRef<{
    x: number;
    y: number;
    sideways: boolean | null;
  } | null>(null);
  // A swipe ends in a click on some browsers, which must not open the session.
  const swallow = useRef(false);
  const rest = swiped ? -REVEAL : 0;
  const x = drag ?? rest;

  const end = () => {
    const sideways = gesture.current?.sideways;
    gesture.current = null;
    if (!sideways || drag === null) return setDrag(null);
    swallow.current = true;
    setDrag(null);
    const open = drag < -REVEAL / 2;
    if (open && !swiped) navigator.vibrate?.(10);
    onSwipe(open);
  };

  return (
    <div
      className={`row-slot ${mark} ${grip ? "grippable" : ""} ${depth ? "nested" : ""}`}
      data-pick
      data-glide
      data-session={sessionKey(s.id, host)}
      style={{ "--vtn": `row-${sessionKey(s.id, host).replace("@", "-")}`, "--depth": Math.min(depth, MAX_INDENT) } as CSSProperties}
    >
      <button
        className="row-close"
        tabIndex={swiped ? 0 : -1}
        aria-hidden={!swiped}
        // With a close-out, its shipped items' clean worktrees go too (#362).
        onClick={() => void (offered(s.status.state, s.work) ? closeOut(s.id, "close", host) : kill(s.id, host))}
      >
        {state === "exited" ? "Remove" : "Close"}
      </button>
      <button
        aria-current={current || undefined}
        className={`row ${bright ? "queued" : ""} ${picked ? "picked" : ""} ${current ? "current" : ""} ${drag !== null ? "dragging" : ""}`}
        style={x ? { transform: `translateX(${x}px)` } : undefined}
        onPointerDown={(e) => {
          swallow.current = false;
          if (e.pointerType !== "mouse")
            gesture.current = { x: e.clientX, y: e.clientY, sideways: null };
        }}
        onPointerMove={(e) => {
          const g = gesture.current;
          if (!g) return;
          const dx = e.clientX - g.x;
          const dy = e.clientY - g.y;
          if (g.sideways === null) {
            if (Math.hypot(dx, dy) < 8) return;
            g.sideways = Math.abs(dx) > Math.abs(dy);
            // Up or down: the page scrolls, and this was never a swipe.
            if (!g.sideways) return void (gesture.current = null);
            e.currentTarget.setPointerCapture(e.pointerId);
          }
          setDrag(Math.max(-REVEAL * 1.4, Math.min(0, rest + dx)));
        }}
        onPointerUp={end}
        onPointerCancel={() => {
          gesture.current = null;
          setDrag(null);
        }}
        onClick={() => {
          if (swallow.current) return void (swallow.current = false);
          if (swiped) return onSwipe(false);
          go(s.id, host);
        }}
      >
        <span className="row-n">{n || ""}</span>
        <StateIcon state={look} word={word} />
        <span className="row-main">
          <span
            className={`row-name state-text-${bright ? look : "plain"}`}
          >
            {s.name}
          </span>
          <span className="row-sub">
            <HostTag host={host} />
            {runLabel(s) ? `${runLabel(s)} · ` : ""}
            {on ? (
              <OnItem {...on} named={named} program={program(s)} quiet={!said && !s.report && !pausedTill} />
            ) : (
              `${program(s)} · ${state === "exited" ? `exited ${s.exited ?? ""}` : word}`
            )}
            {said ? ` · ${said}` : ""}
            {pausedTill ? ` · resets ${pausedTill}` : ""}
            {s.report ? <span className="report"> · {s.report}</span> : null}
            {s.ghost ? <span> · {s.ghost}</span> : null}
            {starter && <span className="sr-only"> · started by {starter}</span>}
          </span>
          {s.overlap ? (
            <span className="row-sub row-overlap">
              {/* An untangling note carries its own ⇄ (backlog #349). */}
              {s.overlap.startsWith("⇄") ? s.overlap : `⚠ ${s.overlap}`}
            </span>
          ) : null}
        </span>
        <span className="row-age">{age(s.status.since_ms, now)}</span>
        <Chevron />
      </button>
      {/* In the chevron's place on hover or keyboard focus (#577). A finger has
          the session's menu, and a row slid open has Close there. */}
      {x === 0 && (
        <button
          className={`row-watch ${s.board != null ? "lit" : ""}`}
          aria-label={`Watch ${s.name}`}
          aria-pressed={s.board != null}
          title={s.board != null ? "Stop watching it (f)" : "Watch it (f)"}
          onClick={() => void setWatch(s.id, s.board == null, host)}
          // Enter here presses it; the page's own Enter opens the picked row.
          onKeyDown={(e) => e.key === "Enter" && e.stopPropagation()}
        >
          <Eye />
        </button>
      )}
      {/* For a pointer only: `<` and `>` do the same from the keyboard. */}
      {x === 0 && grip && (
        <span className="row-grip" aria-hidden title="Drag to reorder" {...grip}>
          <Grip />
        </span>
      )}
    </div>
  );
}
