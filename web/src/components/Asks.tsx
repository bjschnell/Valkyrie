import { useEffect, useRef, useState } from "react";
import { askAccepts, askKey, askSaid, asksIn, askTitle } from "../lib/asks";
import { base } from "../lib/backlog";
import { body } from "../lib/docs";
import { HOME } from "../lib/fleet";
import { isChange } from "../lib/intent";
import { age } from "../lib/time";
import type { Ask, AskShown } from "../proto";
import { answerAsk, itemsOn, movesOn, readAsk, toast, useApp } from "../store";
import { Chevron } from "./icons";
import { useGoOn, useSettling } from "./goOn";
import { Changes, Parts } from "./Intent";
import { Markdown } from "./Markdown";
import { Pieces } from "./Refine";

/** The note with a "not yet", as it's typed: kept by ask, so leaving loses nothing. */
const notes = new Map<string, string>();

/** How long a changed one is on screen before a tap meant for the last one counts. */
const SETTLE = 1000;

/**
 * What session `id`'s agent asks you to accept (#745), over its message box: the thing
 * itself, with Accept and Not yet. One at a time, the one you came for first. `folded`
 * leaves one line of it, while you type or a prompt is up.
 */
export function SessionAsks({ id, host, folded, onDoc }: { id: number; host: string; folded: boolean; onDoc: (key: string) => void }) {
  const moves = useApp((s) => movesOn(s, host));
  const picked = useApp((s) => s.askPicked);
  const asks = asksIn(moves, id, host, picked);
  if (!asks.length) return null;
  const key = askKey(asks[0].of, host);
  return <AskCard key={key} of={asks.length} name={key} ask={asks[0]} host={host} folded={folded} onDoc={onDoc} />;
}

/** The same on plan `id`'s own page, where the session that asked is gone. */
export function PlanAsk({ id, host }: { id: number; host: string }) {
  const ask = useApp((s) => movesOn(s, host).find((m) => m.ask?.of.is === "plan" && m.ask.of.id === id && m.ask.session == null)?.ask);
  if (!ask) return null;
  const key = askKey(ask.of, host);
  return <AskCard key={key} of={1} name={key} ask={ask} host={host} folded={false} />;
}

function AskCard({ ask, name, of, host, folded, onDoc }: { ask: Ask; name: string; of: number; host: string; folded: boolean; onDoc?: (key: string) => void }) {
  const now = useApp((s) => s.now);
  const open = useApp((s) => (host === HOME ? s.status : s.hosts[host]?.status));
  const items = useApp((s) => itemsOn(s, host));
  const [shown, setShown] = useState<AskShown | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [newer, setNewer] = useState(false);
  const [settling, setSettling] = useState(false);
  const [busy, setBusy] = useState(false);
  const goOn = useGoOn();
  const landing = useSettling();
  // The version answered, which goes at once: the push that takes it away may lag.
  const [answered, setAnswered] = useState<string | null>(null);
  const [note, setNoteNow] = useState(() => notes.get(name) ?? null);
  const setNote = (t: string | null) => {
    if (t === null) notes.delete(name);
    else notes.set(name, t);
    setNoteNow(t);
  };
  // Your own choice, over `folded`, until that changes.
  const [mine, setMine] = useState<boolean | null>(null);
  useEffect(() => setMine(null), [folded]);
  const shut = mine ?? folded;

  const seen = useRef<string | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const put = (got: AskShown) => {
    const was = seen.current;
    seen.current = got.ask.mark;
    setShown(got);
    setFailed(null);
    if (!was || was === got.ask.mark) return;
    setNewer(true);
    setSettling(true);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setSettling(false), SETTLE);
  };
  useEffect(() => {
    if (open !== "open") return;
    let stale = false;
    readAsk(ask.of, host).then(
      (got) => stale || put(got),
      (e: Error) => stale || setFailed(e.message),
    );
    return () => {
      stale = true;
    };
  }, [name, ask.mark, open]); // eslint-disable-line react-hooks/exhaustive-deps

  if (answered === ask.mark) return null;
  const by = ask.by || "the agent";
  const send = async (accept: boolean) => {
    if (!shown) return;
    setBusy(true);
    try {
      const { note: heard, changed } = await answerAsk(ask.of, shown.ask.mark, accept, accept ? "" : (note ?? "").trim(), host);
      if (changed) return put(changed);
      setAnswered(shown.ask.mark);
      setNote(null);
      navigator.vibrate?.(10);
      const words = !accept && !!note?.trim();
      if (ask.session == null) toast([accept ? "Accepted." : "Not yet.", heard].filter(Boolean).join(" "));
      else void goOn({ of: { is: "ask", of: ask.of }, host, session: ask.session, said: askSaid(shown, accept), stay: words });
    } catch (e) {
      toast((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const title = askTitle(ask.of, shown);
  const item = shown?.item;
  return (
    <section className="ask-card intent intent-draft" aria-label={title}>
      {/* The message box keeps the keyboard: losing it would unfold this under your tap. */}
      <button className="intent-head ask-head" aria-expanded={!shut} onPointerDown={(e) => e.preventDefault()} onMouseDown={(e) => e.preventDefault()} onClick={() => setMine(!shut)}>
        <span className="accept-tag">{title}</span>
        <span className="intent-by">
          {shut ? (item ? `#${item.number}` : (shown?.doc?.title ?? "")) : `by ${by} · ${age(ask.at * 1000, now)} ago`}
          {of > 1 && ` · 1 of ${of}`}
        </span>
        <Chevron />
      </button>
      {!shut && (
        <>
          {newer && (
            <p className="mockup-new" role="status">
              {by} changed this while you were reading, so nothing was accepted. This is the new version.
            </p>
          )}
          {failed && !shown && <p className="intent-say">Couldn't show it: {failed}</p>}
          {shown && (
            <>
              <h2 className="ask-title">{item ? `#${item.number} ${item.title}` : shown.doc?.title}</h2>
              {note === null ? <Said shown={shown} items={items} host={host} onDoc={onDoc} /> : (
                <label className="field">
                  <span className="field-label">Anything {by} should know? (optional)</span>
                  <textarea rows={3} autoFocus value={note} maxLength={1000} disabled={busy} onChange={(e) => setNote(e.target.value)} />
                </label>
              )}
              {note === null ? (
                <div className="card-actions">
                  <button className="ghost" disabled={busy} onClick={() => setNote("")}>
                    Not yet
                  </button>
                  <button className="primary" disabled={busy || landing || settling || shown.ask.mark !== ask.mark} onClick={() => void send(true)}>
                    {askAccepts(shown)}
                  </button>
                </div>
              ) : (
                <div className="card-actions">
                  <button className="ghost" disabled={busy} onClick={() => setNote(null)}>
                    Cancel
                  </button>
                  <button className="primary" disabled={busy} onClick={() => void send(false)}>
                    Send Not yet
                  </button>
                </div>
              )}
            </>
          )}
        </>
      )}
    </section>
  );
}

/** The thing itself, all of it, scrolling so that its buttons stay in place. */
function Said({ shown, items, host, onDoc }: { shown: AskShown; items: Parameters<typeof Pieces>[0]["items"]; host: string; onDoc?: (key: string) => void }) {
  const { ask, item, pieces = [], doc } = shown;
  const draft = item?.intent_draft;
  const files = item?.attachments ?? [];
  return (
    <>
      {ask.of.is === "item" && item && <p className="ask-meta">{[item.project && base(item.project), item.kind, item.priority].filter(Boolean).join(" · ")}</p>}
      {ask.of.is === "plan" && (
        <p className="ask-meta">
          doc {ask.of.id}
          {onDoc && (
            <>
              {" · "}
              <button className="link" onClick={() => onDoc(String(ask.of.id))}>
                Open in full
              </button>
            </>
          )}
        </p>
      )}
      <div className="ask-body" tabIndex={0} role="group" aria-label="What you'd accept">
        {ask.of.is === "item" && item && (
          <>
            {item.body ? <Markdown text={item.body} /> : <p className="intent-say">Only a title: nothing more was written.</p>}
            {files.length > 0 && <p className="intent-say">With {files.map((f) => base(f)).join(", ")}</p>}
            {draft && <p className="intent-say">Its draft intent is asked about after this.</p>}
          </>
        )}
        {ask.of.is === "intent" && draft && (
          <>
            {isChange(draft) ? <Changes change={draft} /> : <Parts intent={draft} />}
            <Pieces pieces={pieces} items={[...items, ...pieces]} host={host} />
          </>
        )}
        {ask.of.is === "plan" && doc && <Markdown text={body(doc.text ?? "")} />}
      </div>
    </>
  );
}
