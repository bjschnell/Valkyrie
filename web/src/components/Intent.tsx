import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { fitText } from "../lib/fitText";
import { checksKept, editsByPart, formOf, intentChange, isChange, type IntentForm } from "../lib/intent";
import { age } from "../lib/time";
import { draftPieces, seen, withPieces } from "../lib/refine";
import type { Intent, Item, SeenPiece } from "../proto";
import { changeItem, itemsOn, toast, useApp } from "../store";
import { Pieces } from "./Refine";

/** An intent being written: what's typed, what it opened with, and the agent's draft
 * that saving it settles. */
interface Writing {
  form: IntentForm;
  from: Intent | null;
  draft: Intent | null;
  /** The pieces proposed with that draft, settled with it (#732). */
  pieces: SeenPiece[];
}
/** Kept by item, so closing its card loses nothing typed. */
const writing = new Map<string, Writing>();

/**
 * What an item is for (#731), on its card: the intent you accepted, an agent's draft
 * with its answers, or the form while you edit it. `dock` takes the place of the
 * card's own buttons while the form is open. An item without one shows nothing.
 */
export function useIntent(item: Item, host: string): { section: ReactNode; dock: ReactNode } {
  const now = useApp((s) => s.now);
  const key = `${item.id}@${host}`;
  const [edit, setNow] = useState(() => writing.get(key) ?? null);
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState(false);
  const setEdit = (w: Writing | null) => {
    if (w) writing.set(key, w);
    else writing.delete(key);
    setNow(w);
  };
  const closed = item.status === "shipped" || item.status === "dropped";
  const draft = (!closed && item.intent_draft) || null;
  const accepted = item.intent ?? null;
  const items = useApp((s) => itemsOn(s, host));
  const proposed = draftPieces(item, items);
  const pieces = seen(proposed);

  const send = async (change: Parameters<typeof changeItem>[1]) => {
    setBusy(true);
    try {
      return await changeItem(item.id, change, host);
    } finally {
      setBusy(false);
      setSure(false);
    }
  };
  const save = async () => {
    if (!edit || busy) return;
    const change = intentChange(edit.form, edit.from, edit.draft, edit.pieces);
    if (!change) {
      if (edit.draft) toast("No changes, so the draft still waits.");
      return setEdit(null);
    }
    // The daemon refuses a draft that isn't the one it has: say so, and let a second save stand.
    if (edit.draft && JSON.stringify(edit.draft) !== JSON.stringify(draft)) {
      setEdit({ ...edit, draft });
      return toast(draft ? `${draft.by} changed the draft meanwhile. Save again to replace it with yours.` : "The draft is gone. Save again to keep yours.");
    }
    if (edit.draft && JSON.stringify(edit.pieces) !== JSON.stringify(pieces)) {
      setEdit({ ...edit, pieces });
      return toast("Its pieces changed meanwhile. Read them, then save again.");
    }
    if (await send(change)) setEdit(null);
  };

  if (edit)
    return {
      section: (
        <section className="intent" aria-label="Edit intent">
          <div className="intent-head">Edit intent</div>
          <IntentFields form={edit.form} onChange={(form) => setEdit({ ...edit, form })} focus />
          {edit.draft && <Pieces pieces={proposed} items={items} host={host} />}
          {edit.draft && <p className="intent-say">Saving accepts it as you wrote it{pieces.length > 0 && `, and its ${pieces.length === 1 ? "piece" : `${pieces.length} pieces`}`}.</p>}
        </section>
      ),
      dock: (
        <div className="card-actions">
          <button className="ghost" disabled={busy} onClick={() => setEdit(null)}>
            Cancel
          </button>
          <button className="primary" disabled={busy} onClick={() => void save()}>
            Save intent
          </button>
        </div>
      ),
    };

  const open = (from: Intent) => setEdit({ form: formOf(from), from, draft, pieces });
  const changes = isChange(draft);
  const section = (draft || accepted) && (
    <>
      {draft && (
        <section className="intent intent-draft" aria-label={changes ? "Change to the intent" : "Draft intent"}>
          <div className="intent-head">
            <span className="accept-tag">{changes ? "Change to the intent" : "Draft intent"}</span>
            <span className="intent-by">
              by {draft.by} · {age(draft.at * 1000, now)} ago
            </span>
          </div>
          <p className="intent-say">
            {changes ? (
              "What's agreed stands until you accept it."
            ) : (
              <>
                {item.status === "proposed" ? "Accept the item first, then this. Agents don't see it until you do." : "Agents don't see it until you accept it."}
                {accepted && " It would replace the one below."}
              </>
            )}
          </p>
          {changes ? <Changes change={draft} /> : <Parts intent={draft} />}
          <Pieces pieces={proposed} items={items} host={host} />
          <div className="intent-acts">
            {item.status === "open" && (
              <button className="ghost" disabled={busy} onClick={() => void send({ do: "accept_intent", draft, pieces })}>
                Accept {changes ? "change" : withPieces(pieces.length)}
              </button>
            )}
            <button className="ghost" disabled={busy} onClick={() => open(draft)}>
              Edit intent
            </button>
            {/* Nothing brings it back, so it's asked twice. */}
            <button className={`ghost no ${sure ? "item-sure" : ""}`} disabled={busy} onBlur={() => setSure(false)} onClick={() => (sure ? void send({ do: "discard_intent", draft, pieces }) : setSure(true))}>
              {sure ? "Discard for good" : changes ? "Discard change" : "Discard intent"}
            </button>
          </div>
        </section>
      )}
      {accepted && (
        <section className="intent" aria-label="Intent">
          <div className="intent-head">
            Intent <span className="intent-by">{accepted.by === "human" ? "written by you" : `written by ${accepted.by}, accepted by you`}</span>
          </div>
          <Parts intent={accepted} />
          {!closed && !draft && (
            <div className="intent-acts">
              <button className="ghost" onClick={() => open(accepted)}>
                Edit intent
              </button>
            </div>
          )}
        </section>
      )}
    </>
  );
  return { section, dock: null };
}

/** What a change adds, rewords and drops (#746), a line each. */
export function Changes({ change }: { change: Intent }) {
  const kept = checksKept(change);
  return (
    <dl>
      {editsByPart(change).map(({ part, name, edits }) => (
        <div key={name}>
          <dt>{name}</dt>
          <dd>
            <ul className="intent-edits">
              {edits.map((e) => {
                const [sign, does] = !e.was ? ["+", "Added"] : !e.now ? ["−", "Removed"] : ["~", "Changed"];
                return (
                  <li key={`${e.was} ${e.now}`} className={e.now ? undefined : "gone"}>
                    <span aria-hidden="true">{sign}</span>
                    <span>
                      <span className="sr-only">{does}: </span>
                      {e.now || e.was}
                      {e.was && e.now && <span className="intent-was">was: {e.was}</span>}
                    </span>
                  </li>
                );
              })}
            </ul>
            {part === "done_when" && kept && <p className="intent-say">{kept}</p>}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** An intent's parts, each under its name. */
export function Parts({ intent }: { intent: Intent }) {
  const list = (l?: string[]) => (l?.length ? <ul>{l.map((x) => <li key={x}>{x}</li>)}</ul> : null);
  const parts: [string, ReactNode][] = [
    ["Why", intent.why],
    ["What you'll see", intent.see],
    ["Done when", list(intent.done_when)],
    ["Not doing", list(intent.not_doing)],
    ["Assumed", list(intent.assumed)],
  ];
  return (
    <dl>
      {parts.map(([name, said]) => said && (
        <div key={name}>
          <dt>{name}</dt>
          <dd>{said}</dd>
        </div>
      ))}
    </dl>
  );
}

const FIELDS: [keyof IntentForm, string][] = [
  ["why", "Why"],
  ["see", "What you'll see"],
  ["done_when", "Done when, one check a line"],
  ["not_doing", "Not doing, one a line"],
  ["assumed", "Assumed, one a line"],
];

/** An intent's parts to fill in, each optional. */
export function IntentFields({ form, onChange, focus = false }: { form: IntentForm; onChange: (f: IntentForm) => void; focus?: boolean }) {
  return FIELDS.map(([part, name], i) => (
    <label key={part} className="field">
      <span className="field-label">{name}</span>
      <Fitted value={form[part]} focus={focus && i === 0} onChange={(v) => onChange({ ...form, [part]: v })} />
    </label>
  ));
}

function Fitted({ value, focus, onChange }: { value: string; focus: boolean; onChange: (v: string) => void }) {
  const area = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    if (area.current) fitText(area.current, 320, 44);
  }, [value]);
  return <textarea ref={area} rows={1} autoFocus={focus} value={value} onChange={(e) => onChange(e.target.value)} />;
}
