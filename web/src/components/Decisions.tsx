import { useState } from "react";
import { DECISION_KINDS, type CardGroup, type Decision, type DecisionCard, type DecisionKind, type ReviewAction } from "../proto";
import { age } from "../lib/time";
import { USER_SCOPE, scopeName } from "../lib/scope";
import { decide, decisionCards, proposalsOn, review, useApp } from "../store";
import { HOME } from "../lib/fleet";
import { HostGate, HostPicker, usePicked } from "./HostPicker";
import { evidence, parseScope, pinnable, scoping } from "../lib/decisions";
import { atHost, HASH } from "../lib/routes";
import { useCached } from "../cache";
import { usePageKeys } from "../lib/pageKeys";
import { useDesktop } from "./Terminal";
import { MemoryTabs } from "./Nav";
import { Loading } from "./bits";
import { EmptyState, ErrorState } from "./states";
import { Back } from "./icons";
import { Markdown } from "./Markdown";

/** `on box` for another host's card (#524); nothing at home. */
const onHost = (host: string) => (host === HOME ? null : `on ${host}`);

/**
 * The same proposals at the top of the Memory page (#247), open: it's where you'd
 * go to review them, and its shelves only hold what you've accepted.
 */
export function ToReview() {
  // The picked host's proposals (#492); the Inbox lists every connected host's (#524).
  const host = usePicked();
  const proposals = useApp((s) => proposalsOn(s, host));
  if (proposals.length === 0) return null;
  return (
    <section className="to-review" aria-label="Decisions to review">
      <h2 className="section-title">
        To review <span className="count">{proposals.length}</span>
      </h2>
      <div className="cards">
        {proposals.map((d) => (
          <ProposalCard key={`${d.project}#${d.id}`} d={d} host={host} />
        ))}
      </div>
    </section>
  );
}

export function ProposalCard({ d, host = HOME }: { d: Decision; host?: string }) {
  const now = useApp((s) => s.now);
  const [editing, setEditing] = useState(false);
  const who = { human: "you", valkyrie: "Valkyrie, from your correction" }[d.provenance.by] ?? d.provenance.by;
  const where = [scopeName(d.project), d.provenance.session && d.provenance.session !== scopeName(d.project) ? d.provenance.session : null, onHost(host)]
    .filter(Boolean)
    .join(" · ");

  if (d.fresh?.review) return <StaleCard d={d} host={host} />;
  if (scoping(d)) return <ScopeCard d={d} host={host} />;
  return (
    <div className="card-slot">
      <article className="card decision-card">
        <div className="card-head">
          <span className="tag">{d.kind}</span>
          <span className="card-name">#{d.id}</span>
          <span className="card-prog">{where}</span>
          <span className="card-age">{age(d.created * 1000, now)}</span>
        </div>
        {editing ? (
          <DecisionEditor d={d} host={host} busy={false} onDone={() => setEditing(false)} />
        ) : (
          <>
            <p className="decision-title">{d.title}</p>
            {d.body && <Markdown text={d.body} className={`decision-body ${d.kind}`} />}
            {d.scope?.length ? <div className="decision-scope">applies to {d.scope.join(", ")}</div> : null}
            <div className="decision-by">
              proposed by {who}
              {d.supersedes !== undefined && <> · replaces #{d.supersedes}</>}
            </div>
            <div className="card-actions">
              <button className="ghost no" onClick={() => decide(d, "reject", undefined, host)}>
                Reject
              </button>
              <button className="ghost" onClick={() => setEditing(true)}>
                Edit
              </button>
              <button className="primary" onClick={() => decide(d, "accept", undefined, host)}>
                Accept
              </button>
            </div>
          </>
        )}
      </article>
    </div>
  );
}

/** An active decision that may be out of date: its files changed a lot, or it's
 * about something that changes. Agents still get it until it's retired. */
function StaleCard({ d, host }: { d: Decision; host: string }) {
  const [busy, setBusy] = useState(false);
  const act = async (action: ReviewAction) => {
    setBusy(true);
    await review(d, action, host);
    setBusy(false);
  };
  return (
    <div className="card-slot">
      <article className="card decision-card stale">
        <div className="card-head">
          <span className="tag">still true?</span>
          <span className="card-name">#{d.id}</span>
          <span className="card-prog">{[scopeName(d.project), onHost(host)].filter(Boolean).join(" · ")}</span>
        </div>
        <p className="decision-title">{d.title}</p>
        {d.body && <Markdown text={d.body} className={`decision-body ${d.kind}`} />}
        <div className="decision-by">{d.fresh?.review}</div>
        <div className="card-actions">
          <button className="ghost no" disabled={busy} onClick={() => void act({ a: "retire" })}>
            Retire
          </button>
          <button className="primary" disabled={busy} onClick={() => void act({ a: "confirm" })}>
            Still holds
          </button>
        </div>
      </article>
    </div>
  );
}

/** An active decision with a scope proposed for it (ADR-0014 §2): once you take
 * it, agents get its body when they first open a file in it. Until then, and if
 * you keep it everywhere, it stays a title in every session's block. */
function ScopeCard({ d, host }: { d: Decision; host: string }) {
  const [busy, setBusy] = useState(false);
  const [text, setText] = useState((d.proposed_scope ?? []).join(" "));
  const act = async (action: ReviewAction) => {
    setBusy(true);
    await review(d, action, host);
    setBusy(false);
  };
  const scope = parseScope(text);
  return (
    <div className="card-slot">
      <article className="card decision-card">
        <div className="card-head">
          <span className="tag">scope?</span>
          <span className="card-name">#{d.id}</span>
          <span className="card-prog">{[scopeName(d.project), onHost(host)].filter(Boolean).join(" · ")}</span>
        </div>
        <p className="decision-title">{d.title}</p>
        {d.body && <Markdown text={d.body} className={`decision-body ${d.kind}`} />}
        <label className="field">
          <span className="field-label">Applies to</span>
          <input value={text} onChange={(e) => setText(e.target.value)} spellCheck={false} />
        </label>
        <div className="decision-by">agents get it the first time they open a file in these</div>
        <div className="card-actions">
          <button className="ghost no" disabled={busy} onClick={() => void act({ a: "decline_scope" })}>
            Keep everywhere
          </button>
          <button className="primary" disabled={busy || scope.length === 0} onClick={() => void act({ a: "scope", scope })}>
            Scope it
          </button>
        </div>
      </article>
    </div>
  );
}

/** Rewords a decision. A proposal is accepted as it's saved (`revise`), the
 * usual reason to edit one; an active one keeps its status (`edit`). */
export function DecisionEditor({ d, busy, onDone, host = HOME }: { d: Decision; busy: boolean; onDone: () => void; host?: string }) {
  const [title, setTitle] = useState(d.title);
  const [body, setBody] = useState(d.body);
  const [kind, setKind] = useState<DecisionKind>(d.kind);
  const [scope, setScope] = useState((d.scope ?? []).join(" "));
  const [saving, setSaving] = useState(false);
  const habit = d.project === USER_SCOPE;
  const save = async () => {
    setSaving(true);
    const a = d.status === "proposed" ? "revise" : "edit";
    const ok = await review(d, { a, title, body, kind, ...(habit ? {} : { scope: parseScope(scope) }) }, host);
    setSaving(false);
    if (ok) onDone();
  };
  return (
    <div className="decision-edit">
      <div className="seg" role="radiogroup" aria-label="Kind">
        {DECISION_KINDS.map((k) => (
          <button
            key={k}
            role="radio"
            aria-checked={kind === k}
            className={`seg-item ${kind === k ? "on" : ""}`}
            onClick={() => setKind(k)}
          >
            {k}
          </button>
        ))}
      </div>
      <label className="field">
        <span className="field-label">Title</span>
        <input value={title} onChange={(e) => setTitle(e.target.value)} maxLength={200} />
      </label>
      <label className="field">
        <span className="field-label">Why</span>
        <textarea value={body} onChange={(e) => setBody(e.target.value)} rows={kind === "skill" ? 12 : 4} maxLength={kind === "skill" ? 12000 : 4000} />
      </label>
      {!habit && (
        <label className="field">
          <span className="field-label">Applies to (globs; empty: everywhere)</span>
          <input value={scope} onChange={(e) => setScope(e.target.value)} placeholder="crates/foo/** web/src/*.ts" spellCheck={false} />
        </label>
      )}
      <div className="card-actions">
        <button className="ghost" disabled={saving} onClick={onDone}>
          Cancel
        </button>
        <button className="primary" disabled={busy || saving || !title.trim()} onClick={() => void save()}>
          {d.status === "proposed" ? "Save & accept" : "Save"}
        </button>
      </div>
    </div>
  );
}

/** How each group of the review queue is headed, in the daemon's order. */
const GROUPS: [CardGroup, string][] = [
  ["look", "Needs a look"],
  ["due", "Due for a check"],
  ["working", "Working"],
  ["quiet", "No evidence either way"],
];

/** A day, `YYYY-MM-DD`, in local time. */
const day = (secs: number) => {
  const d = new Date(secs * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
};

const cardKey = (c: DecisionCard) => `${c.decision.project}#${c.decision.id}`;

/**
 * Memory's Review tab (backlog #550): every decision in use with the evidence
 * on whether it works, what needs a look first. Keep says it still holds (its
 * review date starts over), Reword edits it, Retire stops it reaching agents,
 * Pin puts it in every session's block. Those due only by date, and those
 * with no evidence either way, are kept all at once or retired one by one.
 */
export function DecisionReview() {
  const host = usePicked();
  const desktop = useDesktop();
  const { data: cards, failed, reload } = useCached(`decision-cards${atHost(host)}`, () => decisionCards(host), undefined, host);
  const [sel, setSel] = useState(0);
  const [opened, setOpened] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [armed, setArmed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const list = cards ?? [];
  const picked = list[Math.min(sel, list.length - 1)] ?? null;
  // A group kept all at once: age alone, or no evidence either way.
  const batched = (g: CardGroup) => g === "due" || g === "quiet";

  const act = async (c: DecisionCard, action: ReviewAction) => {
    setBusy(true);
    setArmed(null);
    await review(c.decision, action, host);
    await reload();
    setBusy(false);
  };
  const retire = (c: DecisionCard) => {
    // Twice, as x is: the first press only says what the second does.
    if (armed !== cardKey(c)) return setArmed(cardKey(c));
    void act(c, { a: "retire" });
  };
  const keepAll = async (group: CardGroup) => {
    setBusy(true);
    for (const c of list.filter((c) => c.group === group)) await review(c.decision, { a: "confirm" }, host);
    await reload();
    setBusy(false);
  };
  const pin = (c: DecisionCard) => void act(c, { a: c.decision.pinned ? "unpin" : "pin" });
  const pick = (i: number) => {
    const next = Math.max(0, Math.min(list.length - 1, i));
    setSel(next);
    setArmed(null);
    document.querySelectorAll<HTMLElement>(".review-slot")[next]?.scrollIntoView({ block: "nearest" });
  };
  const back = () => (location.hash = desktop ? "#/" : HASH.memory);
  const live = (f: (c: DecisionCard) => void) => () => {
    if (picked && !busy && editing === null) f(picked);
  };
  usePageKeys("decision-review", {
    j: () => pick(sel + 1),
    k: () => pick(sel - 1),
    Enter: live((c) => setOpened((o) => (o === cardKey(c) ? null : cardKey(c)))),
    a: live((c) => void act(c, { a: "confirm" })),
    e: live((c) => setEditing(cardKey(c))),
    x: live(retire),
    p: live((c) => pinnable(c.decision) && pin(c)),
    A: () => picked && batched(picked.group) && !busy && editing === null && void keepAll(picked.group),
    Escape: () => (editing !== null ? setEditing(null) : opened !== null ? setOpened(null) : back()),
    q: back,
  });

  let at = -1;
  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={back}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Memory</h1>
        </div>
        <HostPicker />
      </header>
      <MemoryTabs />
      <main className="inbox">
        <HostGate host={host}>
          <p className="decisions-about">
            Each decision in use, with the evidence on whether it works: what needs a look first, then those only past their review date, the ones with no
            evidence either way last. Keep what holds, reword
            what isn&apos;t landing, retire the rest.
          </p>
          {cards === null && (failed !== null ? <ErrorState what="the review" why={failed} onRetry={reload} /> : <Loading rows={4} />)}
          {cards !== null && list.length === 0 && <EmptyState title="Nothing in use yet" hint="What you accept is reviewed here, with the evidence on whether it works." />}
          {GROUPS.map(([group, label]) => {
            const these = list.filter((c) => c.group === group);
            if (these.length === 0) return null;
            return (
              <section key={group} className="mem-group" aria-label={label}>
                <h2 className="section-title">
                  {label} <span className="count">{these.length}</span>
                  {batched(group) && (
                    <button className="ghost review-keep-all" disabled={busy} onClick={() => void keepAll(group)}>
                      Keep all
                    </button>
                  )}
                </h2>
                <div className="cards">
                  {these.map((c) => {
                    at += 1;
                    const i = at;
                    const key = cardKey(c);
                    return (
                      <div key={key} className={`card-slot review-slot ${picked && cardKey(picked) === key ? "picked" : ""}`} onClick={() => setSel(i)}>
                        <ReviewCard
                          c={c}
                          host={host}
                          busy={busy}
                          open={opened === key}
                          picked={picked !== null && cardKey(picked) === key}
                          editing={editing === key}
                          armed={armed === key}
                          onKeep={() => void act(c, { a: "confirm" })}
                          onReword={() => setEditing(key)}
                          onEdited={() => {
                            setEditing(null);
                            void reload();
                          }}
                          onRetire={() => retire(c)}
                          onPin={() => pin(c)}
                          onToggle={() => setOpened((o) => (o === key ? null : key))}
                        />
                      </div>
                    );
                  })}
                </div>
              </section>
            );
          })}
        </HostGate>
      </main>
    </div>
  );
}

/** One decision in the review queue: what it is, when you stood behind it and
 * what it came from, its reach, its evidence and what you said, the actions. A
 * card with no evidence either way is a short row. */
function ReviewCard({
  c,
  host,
  busy,
  open,
  picked,
  editing,
  armed,
  onKeep,
  onReword,
  onEdited,
  onRetire,
  onPin,
  onToggle,
}: {
  c: DecisionCard;
  host: string;
  busy: boolean;
  open: boolean;
  picked: boolean;
  editing: boolean;
  armed: boolean;
  onKeep: () => void;
  onReword: () => void;
  onEdited: () => void;
  onRetire: () => void;
  onPin: () => void;
  onToggle: () => void;
}) {
  const d = c.decision;
  const said = evidence(c);
  const quiet = c.group === "quiet";
  const quotes = [
    ...(c.overridden?.said ?? []).map((o) => ({ where: `${day(o.at)} · ${o.how} · ${o.repo}, session ${o.session}`, said: o.said })),
    ...(c.restated ?? []).map((r) => ({ where: `${day(r.at)} · said again, session ${r.session}`, said: r.said })),
  ];
  return (
    <article className={`card decision-card review-card ${said.some((e) => e.look) ? "look" : ""}`}>
      <div className="card-head">
        <span className="tag">{d.kind}</span>
        <span className="card-name">#{d.id}</span>
        <span className="card-prog">{[scopeName(d.project), d.pinned ? "pinned" : null, onHost(host)].filter(Boolean).join(" · ")}</span>
        <span className="card-age">accepted {day(c.accepted)}</span>
      </div>
      {editing ? (
        <DecisionEditor d={d} host={host} busy={busy} onDone={onEdited} />
      ) : (
        <>
          <button className="decision-title review-title" onClick={onToggle} aria-expanded={open}>
            {d.title}
          </button>
          {open && d.body && <Markdown text={d.body} className={`decision-body ${d.kind}`} />}
          {!quiet && (
            <>
              {c.quote && <div className="decision-by">from “{c.quote}”</div>}
              <div className="decision-by">
                reached {c.sessions} sessions in 90 days, read whole in {c.reads} · by {d.provenance.by}
              </div>
              <ul className="review-evidence">
                {said.map((e) => (
                  <li key={e.text} className={e.look ? "look" : ""}>
                    {e.text}
                  </li>
                ))}
              </ul>
              {quotes.length > 0 && (
                <ul className="review-quotes">
                  {quotes.map((q, i) => (
                    <li key={i}>
                      <span className="review-where">{q.where}</span>
                      <q>{q.said}</q>
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}
          {quiet && (
            <div className="decision-by">
              reached {c.sessions} sessions in 90 days, read whole in {c.reads}
              {c.quote && <> · from “{c.quote}”</>}
            </div>
          )}
          <div className="card-actions">
            <button className="ghost no" disabled={busy} onClick={onRetire}>
              {armed ? "Retire: sure?" : "Retire"}
            </button>
            {pinnable(d) && (
              <button className="ghost" disabled={busy} onClick={onPin}>
                {d.pinned ? "Unpin" : "Pin"}
              </button>
            )}
            <button className="ghost" disabled={busy} onClick={onReword}>
              Reword
            </button>
            {/* One primary a view: only the selected card's Keep. */}
            <button className={picked ? "primary" : "ghost"} disabled={busy} onClick={onKeep}>
              Keep
            </button>
          </div>
        </>
      )}
    </article>
  );
}
