// The records in the attention queue (#251): a disk running low (#300), agents
// waiting for memory (#593), a job's
// failed run (#527), decisions
// agents proposed and the supervisor's ready items, each batched as one row that
// opens to its list (#687), proposed jobs, and agent-filed backlog items batched
// per repository. Each is a row with a square marker and its kind in a word
// (#338) that opens into the card that answers it; sessions keep their round dot
// and their own card.
import { useMemo, useState, type ReactNode } from "react";
import { attention, bytes, entryLine, filedLine, holdingUp, memoryTitle, memoryWhy, moveDo, moveOpens, needsCount, onlySetAside, recordLine, type Attn, type BatchAttn, type Entry, type MoveAttn, type RecordAttn } from "../lib/attention";
import { askKey } from "../lib/asks";
import { base, launchesOn } from "../lib/backlog";
import { HOME, sessionHash } from "../lib/fleet";
import { heldNote } from "../lib/quota";
import { headline, outcome, reportHash, waitingReports } from "../lib/reports";
import { docHash, HASH, itemHash } from "../lib/routes";
import { openToReply } from "../lib/reply";
import { age } from "../lib/time";
import { answerLaunch, approvePlan, freeDisk, hideFindings, openBacklogAt, setStatus, useApp } from "../store";
import type { Item, LaunchOffer, Move } from "../proto";
import { ProposalCard } from "./Decisions";
import { JobProposalCard } from "./JobProposalCard";
import { Chevron } from "./icons";

/** Everything waiting on you, in the order it's drawn: one list. */
export function useAttention(): Attn[] {
  const queue = useApp((s) => s.queue);
  const moves = useApp((s) => s.moves);
  const proposals = useApp((s) => s.proposals);
  const launches = useApp((s) => s.launches);
  const items = useApp((s) => s.items);
  const disk = useApp((s) => s.disk);
  const memory = useApp((s) => s.memory);
  const doctor = useApp((s) => s.doctor);
  const hosts = useApp((s) => s.hosts);
  const jobProposals = useApp((s) => s.jobProposals);
  const reports = useApp((s) => s.reports);
  return useMemo(() => {
    // Another host waits here only while it's connected.
    const open = Object.entries(hosts).filter(([, h]) => h.status === "open");
    const far = open.map(([host, h]) => ({
      host,
      queue: h.queue,
      moves: h.moves,
      proposals: h.proposals,
      launches: h.launches,
      items: h.items,
      jobProposals: h.jobProposals,
      disk: h.disk,
      memory: h.memory,
    }));
    const failed = waitingReports(
      reports,
      open.map(([host, h]) => ({ host, reports: h.reports })),
    );
    return attention({ queue, moves, proposals, launches, items, disk, memory, doctor, far, jobProposals, failed });
  }, [queue, moves, proposals, launches, items, disk, memory, doctor, hosts, jobProposals, reports]);
}

/** How many wait on you: the one number the heading, badge and title show. */
export const useNeedsCount = (): number => needsCount(useAttention());

export type RecordItem = RecordAttn;

export const isRecord = (a: Attn): a is RecordItem =>
  a.kind !== "ask" && a.kind !== "stuck" && a.kind !== "done" && a.kind !== "move";

export const isBatch = (a: Attn): a is BatchAttn => a.kind === "decide" || a.kind === "ready";

export const isMove = (a: Attn): a is MoveAttn => a.kind === "move";

/** Opens what a move on `host` is about (#359): the session with its reply box
 * focused, the PR to merge, the plan doc, the item. */
export function openMove(m: Move, host: string = HOME): void {
  const d = m.door;
  // Where its agent asks, with the answer beside it (#745). With no session left, its
  // own page has it.
  if (m.ask?.session != null) {
    useApp.setState({ askPicked: askKey(m.ask.of, host) });
    location.hash = sessionHash(m.ask.session, host);
    return;
  }
  switch (d.to) {
    case "session":
      return openToReply(d.id, host);
    case "pr":
      // A merge steps through every merge-ready PR in the merge order (#365):
      // home's only, so another host's opens the PR.
      if (m.kind === "merge" && host === HOME) location.hash = HASH.run;
      else window.open(d.url, "_blank", "noopener");
      return;
    case "doc":
      location.hash = docHash(String(d.id), host);
      return;
    case "item":
      location.hash = itemHash(d.id, host);
      return;
    case "resume":
      location.hash = HASH.history;
      return;
  }
}

/** Does a move's one tap on its host, where the Inbox can: approves a plan, ships or accepts an item. */
export function doMove(m: Move, host: string = HOME): boolean {
  const act = moveDo(m);
  if (!act) return false;
  if (act.to === "approve") void approvePlan(act.doc, host);
  // An accept's item is proposed; the move names its number (#476).
  else setStatus(act.item, act.to === "ship" ? "shipped" : "open", host, { was: act.to === "accept" ? "proposed" : undefined, number: act.number });
  return true;
}

/**
 * One move in Needs you (#359): the verb and its object, what the work is, any
 * ⚠ the facts raised. The row opens what it's about; Approve, Ship or Accept
 * beside it does the move in one tap.
 */
export function MoveRow({ a, picked }: { a: MoveAttn; picked: boolean }) {
  const now = useApp((s) => s.now);
  const m = a.move;
  const act = moveDo(m);
  // What it holds up first: a narrow row cuts the end (#758).
  const sub = [holdingUp(m.holds), a.host === HOME ? null : `on ${a.host}`, m.what, m.from.length > 1 ? `${m.from.length} sessions` : null].filter(Boolean).join(" · ");
  return (
    <div className={`attn-slot move-slot ${picked ? "picked" : ""}`} data-pick>
      <button className={`row attn-row ${picked ? "picked" : ""}`} onClick={() => openMove(m, a.host)} title={moveOpens(m, a.host)}>
        <span className={`attn-mark ${m.quiet ? "" : "attn-move"}`} aria-hidden />
        <span className="row-main">
          <span className="row-name">{m.quiet ? m.text.replace(/^./, (c) => c.toUpperCase()) : m.text}</span>
          <span className="row-sub">
            {sub}
            {(m.marks ?? []).map((k) => (
              <span key={k} className="move-mark">
                {" "}
                {k}
              </span>
            ))}
          </span>
        </span>
        <span className="row-age">{age(a.since, now)}</span>
        {!act && <span className="attn-go">{moveOpens(m, a.host)}</span>}
      </button>
      {act && (
        <button className="move-do" onClick={() => doMove(m, a.host)}>
          {act.label}
        </button>
      )}
    </div>
  );
}

/** The backlog with its To accept tray open on `a`'s items, whatever it filtered (#435). */
export const triage = (a: { items: Item[]; host: string }) => (a.items[0] ? openBacklogAt(a.items[0].id, a.host) : void (location.hash = HASH.backlog));

/** Opens a failed run's report (#527), which reads it and so clears it. */
export const openFailed = (a: { report: { id: number }; host: string }) =>
  void (location.hash = reportHash(a.report.id, a.host));

/** A record whose row goes somewhere rather than opening a card. */
const goes = (a: RecordItem) => a.kind === "filed" || a.kind === "failed";

/**
 * One record in Needs you. A Filed row opens the backlog to triage, a Failed
 * row its report; another opens into the card that answers it, while it's picked
 * or tapped open. One that batches several opens to their list instead, each
 * its own row and card (#687).
 */
export function RecordRow({
  a,
  picked,
  open,
  current,
  list,
  onToggle,
}: {
  a: RecordItem;
  picked: boolean;
  open: boolean;
  /** Its card is in the pane beside the list, so it isn't drawn here too. */
  current: boolean;
  /** A batch's list, drawn under its row while it's open; no card then. */
  list?: ReactNode;
  onToggle: () => void;
}) {
  const now = useApp((s) => s.now);
  const { word, name, where, ask } = recordLine(a);
  const several = isBatch(a) && a.list.length > 1;
  const shown = !list && !several && (open || picked) && !current && !goes(a);
  return (
    <div className={`attn-slot ${picked ? "picked" : ""}`} data-pick>
      <button
        className={`row attn-row ${picked ? "picked" : ""} ${current ? "current" : ""}`}
        aria-current={current || undefined}
        aria-expanded={!goes(a) ? shown || !!list : undefined}
        onClick={a.kind === "filed" ? () => triage(a) : a.kind === "failed" ? () => openFailed(a) : onToggle}
      >
        <span className={`attn-mark attn-${a.kind} ${a.kind === "memory" && onlySetAside(a.low) ? "attn-soon" : ""}`} aria-hidden />
        <span className="row-main">
          <span className="row-name">
            {word !== name && <span className="attn-kind">{word} </span>}
            {name}
          </span>
          <span className="row-sub">
            {where && <span className="attn-where">{where} · </span>}
            {ask}
          </span>
        </span>
        <span className="row-age">{age(a.since, now)}</span>
        {a.kind === "filed" ? (
          <span className="attn-go">Accept</span>
        ) : a.kind === "failed" ? (
          <span className="attn-go">Open</span>
        ) : (
          <Chevron />
        )}
      </button>
      {shown && <RecordCard a={a} />}
      {list && <div className="attn-list">{list}</div>}
    </div>
  );
}

/** One of an open batch's list (#687): its row, and the card that answers it
 * while it's picked or tapped open. */
export function EntryRow({ e, picked, open, current, onToggle }: { e: Entry; picked: boolean; open: boolean; current: boolean; onToggle: () => void }) {
  const now = useApp((s) => s.now);
  const { name, where, ask } = entryLine(e);
  const shown = (open || picked) && !current;
  return (
    <div className={`attn-slot ${picked ? "picked" : ""}`} data-pick>
      <button
        className={`row attn-row ${picked ? "picked" : ""} ${current ? "current" : ""}`}
        aria-current={current || undefined}
        aria-expanded={shown}
        onClick={onToggle}
      >
        <span className="row-main">
          <span className="row-name">{name}</span>
          <span className="row-sub">
            <span className="attn-where">{where} · </span>
            {ask}
          </span>
        </span>
        <span className="row-age">{age(e.since, now)}</span>
        <Chevron />
      </button>
      {shown && <EntryCard e={e} />}
    </div>
  );
}

const EntryCard = ({ e }: { e: Entry }) =>
  e.what === "decision" ? <ProposalCard d={e.decision} host={e.host} /> : <LaunchCard offer={e.offer} host={e.host} />;

/** The card that answers a record: Accept · Edit · Reject for a decision, Start or
 * Leave for a ready item, Approve · Edit · Reject for a proposed job, Accept or
 * drop for filed items. A batch's is its oldest's, as in the TUI. */
export function RecordCard({ a }: { a: RecordItem }) {
  if (a.kind === "filed") return <FiledCard a={a} />;
  if (a.kind === "disk") return <DiskCard a={a} />;
  if (a.kind === "memory") return <MemoryCard a={a} />;
  if (a.kind === "doctor") return <DoctorCard a={a} />;
  if (a.kind === "failed") return <FailedCard a={a} />;
  if (a.kind === "job") return <JobProposalCard p={a.proposal} host={a.host} />;
  return <EntryCard key={a.list[0].key} e={a.list[0]} />;
}

function LaunchCard({ offer, host }: { offer: LaunchOffer; host: string }) {
  const [busy, setBusy] = useState(false);
  const act = async (start: boolean) => {
    setBusy(true);
    try {
      await answerLaunch(offer, start, host);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">{offer.held ? "held" : "ready"}</span>
        <span className="supervisor-card-title">
          #{offer.number} {offer.title}
        </span>
      </div>
      <div className="supervisor-card-sub">
        {offer.why} · on {launchesOn(offer)} · {base(offer.project)}
        {host !== HOME && ` · on ${host}`}
      </div>
      {offer.held && <div className="supervisor-card-sub">{heldNote(offer.held)}</div>}
      <div className="order-actions">
        <button className="ghost" disabled={busy} onClick={() => void act(false)}>
          Leave
        </button>
        <button className="primary" disabled={busy} onClick={() => void act(true)}>
          {offer.held ? "Start anyway" : "Start"}
        </button>
      </div>
    </section>
  );
}

/** A disk running low: how much is free on each, and Free space, which deletes
 * every worktree's cargo `target/` nothing built in for an hour, on the host
 * that's low. */
function DiskCard({ a }: { a: Extract<RecordItem, { kind: "disk" }> }) {
  const [busy, setBusy] = useState(false);
  const free = async () => {
    setBusy(true);
    try {
      await freeDisk(a.host);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">disk</span>
        <span className="supervisor-card-title">Disk low{a.host !== HOME && ` on ${a.host}`}</span>
      </div>
      <ul className="attn-filed-list">
        {a.low.map((d) => (
          <li key={d.path}>
            {bytes(d.free)} free of {bytes(d.total)} <span className="attn-where">{d.path}</span>
          </li>
        ))}
      </ul>
      <div className="supervisor-card-sub">
        Agents' worktrees build their own target/, up to 24 GB each. Free space deletes each one nothing built in for an hour.
      </div>
      <div className="order-actions">
        <button className="primary" disabled={busy} onClick={() => void free()}>
          {busy ? "Freeing…" : "Free space"}
        </button>
      </div>
    </section>
  );
}

/** `text` with its `commands` set as code. */
const withCode = (text: string): ReactNode[] =>
  text.split("`").map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part));

/** What's wrong with this install (#373): each finding and the command for it,
 * which the user runs in a terminal. Hide holds until there's another. */
function DoctorCard({ a }: { a: Extract<RecordItem, { kind: "doctor" }> }) {
  const [busy, setBusy] = useState(false);
  const hide = async () => {
    setBusy(true);
    try {
      await hideFindings();
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">install</span>
        <span className="supervisor-card-title">Install needs a look</span>
      </div>
      {a.findings.map((f) => (
        <div key={f.title} className="doctor-finding">
          <div>{f.title}</div>
          {(f.lines ?? []).map((l) => (
            <div key={l} className="attn-where">
              {l}
            </div>
          ))}
          {f.todo && <div className="supervisor-card-sub">{withCode(f.todo)}</div>}
          {f.fixable && <div className="supervisor-card-sub">{withCode("`valk doctor --fix` puts it right")}</div>}
        </div>
      ))}
      <div className="supervisor-card-sub">{withCode("Run `valk doctor` in a terminal to look again.")}</div>
      <div className="order-actions">
        <button className="ghost" disabled={busy} onClick={() => void hide()}>
          Hide until there's more
        </button>
      </div>
    </section>
  );
}

/** Agents held back for want of memory (#593): why, and which. Nothing to press:
 * they go once there's room. */
function MemoryCard({ a }: { a: Extract<RecordItem, { kind: "memory" }> }) {
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">memory</span>
        <span className="supervisor-card-title">{memoryTitle(a.low)}{a.host !== HOME && ` on ${a.host}`}</span>
      </div>
      <div className="supervisor-card-sub">{memoryWhy(a.low)}</div>
      <ul className="attn-filed-list">
        {a.low.held.map((h) => (
          <li key={`${h.what}${h.since_ms}`}>{h.what}</li>
        ))}
      </ul>
      <div className="supervisor-card-sub">{onlySetAside(a.low) ? "These start shortly, once those have settled." : "Close something to make room."} What you start yourself isn't held.</div>
    </section>
  );
}

/** A job's failed run (#527), beside the list: what went wrong and Open, which
 * reads the report and takes it out of Needs you. */
function FailedCard({ a }: { a: Extract<RecordItem, { kind: "failed" }> }) {
  const r = a.report;
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">failed</span>
        <span className="supervisor-card-title">
          {r.job} · {outcome(r)}
        </span>
      </div>
      <div className="supervisor-card-sub">
        {[a.host === HOME ? null : `on ${a.host}`, headline(r) || "no message"].filter(Boolean).join(" · ")}
      </div>
      <div className="supervisor-card-sub">Waits here until you open it or the job's next run ends.</div>
      <div className="order-actions">
        <button className="primary" onClick={() => openFailed(a)}>
          Open report
        </button>
      </div>
    </section>
  );
}

function FiledCard({ a }: { a: Extract<RecordItem, { kind: "filed" }> }) {
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">filed</span>
        <span className="supervisor-card-title">
          {filedLine(a)}
          {a.host !== HOME && ` · on ${a.host}`}
        </span>
      </div>
      <ul className="attn-filed-list">
        {a.items.map((i) => (
          <li key={i.id}>
            <span className="attn-where">#{i.number}</span> {i.title}
          </li>
        ))}
      </ul>
      <div className="order-actions">
        <button className="primary" onClick={() => triage(a)}>
          Accept or drop
        </button>
      </div>
    </section>
  );
}
