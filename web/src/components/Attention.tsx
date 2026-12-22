// The records in the attention queue (#251): a disk running low (#300), decisions
// agents proposed, the supervisor's ready items, and agent-filed backlog items
// batched per repository. Each is a row with a square marker and its kind in a word
// (#338) that opens into the card that answers it; sessions keep their round dot
// and their own card.
import { useMemo, useState } from "react";
import { attention, bytes, filedLine, moveDo, moveOpens, recordLine, type Attn, type MoveAttn, type RecordAttn } from "../lib/attention";
import { base, launchesOn } from "../lib/backlog";
import { HOME } from "../lib/fleet";
import { docHash, HASH } from "../lib/routes";
import { openToReply } from "../lib/reply";
import { age } from "../lib/time";
import { answerLaunch, approvePlan, freeDisk, openBacklogAt, setStatus, useApp } from "../store";
import type { Item, LaunchOffer, Move } from "../proto";
import { ProposalCard } from "./Decisions";
import { JobProposalCard } from "./JobProposalCard";
import { Chevron } from "./icons";

/** Everything waiting on you, in the order it's drawn: one list, one count. */
export function useAttention(): Attn[] {
  const queue = useApp((s) => s.queue);
  const moves = useApp((s) => s.moves);
  const proposals = useApp((s) => s.proposals);
  const launches = useApp((s) => s.launches);
  const items = useApp((s) => s.items);
  const disk = useApp((s) => s.disk);
  const hosts = useApp((s) => s.hosts);
  const jobProposals = useApp((s) => s.jobProposals);
  return useMemo(() => {
    // Another host waits here only while it's connected (ADR-0026 §3).
    const far = Object.entries(hosts)
      .filter(([, h]) => h.status === "open")
      .map(([host, h]) => ({ host, queue: h.queue }));
    return attention({ queue, moves, proposals, launches, items, disk, far, jobProposals });
  }, [queue, moves, proposals, launches, items, disk, hosts, jobProposals]);
}

export type RecordItem = RecordAttn;

export const isRecord = (a: Attn): a is RecordItem =>
  a.kind === "decide" || a.kind === "filed" || a.kind === "disk";

export const isMove = (a: Attn): a is MoveAttn => a.kind === "move";

/** Opens what a move is about (#359): the session with its reply box focused,
 * the PR to merge, the plan doc, the item. */
export function openMove(m: Move): void {
  const d = m.door;
  switch (d.to) {
    case "session":
      return openToReply(d.id);
    case "pr":
      // A merge steps through every merge-ready PR in the merge order (#365).
      if (m.kind === "merge") location.hash = HASH.run;
      else window.open(d.url, "_blank", "noopener");
      return;
    case "doc":
      location.hash = docHash(String(d.id));
      return;
    case "item":
      location.hash = `#/backlog/${d.id}`;
      return;
    case "resume":
      location.hash = HASH.history;
      return;
  }
}

/** Does a move's one tap, where the Inbox can: approves a plan, ships or accepts an item. */
export function doMove(m: Move): boolean {
  const act = moveDo(m);
  if (!act) return false;
  if (act.to === "approve") void approvePlan(act.doc);
  // An accept's item is proposed; the move names its number (#476).
  else setStatus(act.item, act.to === "ship" ? "shipped" : "open", HOME, { was: act.to === "accept" ? "proposed" : undefined, number: act.number });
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
  const sub = [m.what, m.from.length > 1 ? `${m.from.length} sessions` : null].filter(Boolean).join(" · ");
  return (
    <div className={`attn-slot move-slot ${picked ? "picked" : ""}`} data-pick>
      <button className={`row attn-row ${picked ? "picked" : ""}`} onClick={() => openMove(m)} title={moveOpens(m)}>
        <span className="attn-mark attn-move" aria-hidden />
        <span className="row-main">
          <span className="row-name">{m.text}</span>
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
        <span className="row-age">{age(m.last_ms, now)}</span>
        {!act && <span className="attn-go">{moveOpens(m)}</span>}
      </button>
      {act && (
        <button className="move-do" onClick={() => doMove(m)}>
          {act.label}
        </button>
      )}
    </div>
  );
}

/** The backlog with its To accept tray open on `a`'s items, whatever it filtered (#435). */
export const triage = (a: { items: Item[] }) => (a.items[0] ? openBacklogAt(a.items[0].id) : void (location.hash = HASH.backlog));

/**
 * One record in Needs you. A Filed row opens the backlog to triage; a Decide row
 * opens into the card that answers it, while it's picked or tapped open.
 */
export function RecordRow({
  a,
  picked,
  open,
  current,
  onToggle,
}: {
  a: RecordItem;
  picked: boolean;
  open: boolean;
  /** Its card is in the pane beside the list, so it isn't drawn here too. */
  current: boolean;
  onToggle: () => void;
}) {
  const now = useApp((s) => s.now);
  const { word, name, where, ask } = recordLine(a);
  const shown = (open || picked) && !current;
  return (
    <div className={`attn-slot ${picked ? "picked" : ""}`} data-pick>
      <button
        className={`row attn-row ${picked ? "picked" : ""} ${current ? "current" : ""}`}
        aria-current={current || undefined}
        aria-expanded={a.kind !== "filed" ? shown : undefined}
        onClick={a.kind === "filed" ? () => triage(a) : onToggle}
      >
        <span className={`attn-mark attn-${a.kind}`} aria-hidden />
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
        {a.kind === "filed" ? <span className="attn-go">Accept</span> : <Chevron />}
      </button>
      {a.kind !== "filed" && shown && <RecordCard a={a} />}
    </div>
  );
}

/** The card that answers a record: Accept · Edit · Reject for a decision, Start or
 * Leave for a ready item, Approve · Edit · Reject for a proposed job, Accept or
 * drop for filed items. */
export function RecordCard({ a }: { a: RecordItem }) {
  if (a.kind === "filed") return <FiledCard a={a} />;
  if (a.kind === "disk") return <DiskCard a={a} />;
  switch (a.what) {
    case "decision":
      return <ProposalCard d={a.decision} />;
    case "launch":
      return <LaunchCard offer={a.offer} />;
    case "job":
      return <JobProposalCard p={a.proposal} />;
  }
}

function LaunchCard({ offer }: { offer: LaunchOffer }) {
  const [busy, setBusy] = useState(false);
  const act = async (start: boolean) => {
    setBusy(true);
    try {
      await answerLaunch(offer, start);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">ready</span>
        <span className="supervisor-card-title">
          #{offer.number} {offer.title}
        </span>
      </div>
      <div className="supervisor-card-sub">
        {offer.why} · on {launchesOn(offer)} · {base(offer.project)}
      </div>
      <div className="order-actions">
        <button className="ghost" disabled={busy} onClick={() => void act(false)}>
          Leave
        </button>
        <button className="primary" disabled={busy} onClick={() => void act(true)}>
          Start
        </button>
      </div>
    </section>
  );
}

/** A disk running low: how much is free on each, and Free space, which deletes
 * every worktree's cargo `target/` nothing built in for an hour. */
function DiskCard({ a }: { a: Extract<RecordItem, { kind: "disk" }> }) {
  const [busy, setBusy] = useState(false);
  const free = async () => {
    setBusy(true);
    try {
      await freeDisk();
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">disk</span>
        <span className="supervisor-card-title">Disk low</span>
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

function FiledCard({ a }: { a: Extract<RecordItem, { kind: "filed" }> }) {
  return (
    <section className="supervisor-card">
      <div className="supervisor-card-head">
        <span className="tag">filed</span>
        <span className="supervisor-card-title">{filedLine(a)}</span>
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
