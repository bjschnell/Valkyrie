import { useState } from "react";
import { itemHash } from "../lib/routes";
import { age } from "../lib/time";
import type { Item, MeantAnswer } from "../proto";
import { changeItem, itemsOn, useApp } from "../store";

/** What's different, as it's typed: kept by item, so closing its card loses nothing. */
const saying = new Map<string, string>();

/** Whether the question on a shipped item is open: asked, neither answered nor dismissed. */
const asked = (item: Item): number | null => (item.status === "shipped" && !item.meant?.answer && item.meant?.asked) || null;

/**
 * "Is this what you meant?" (#747), on a shipped item over the intent it's about: a no
 * files what you say as a new item. Answered, a line says so; and an item a no filed
 * says which it came from.
 */
export function Meant({ item, host }: { item: Item; host: string }) {
  const now = useApp((s) => s.now);
  const items = useApp((s) => itemsOn(s, host));
  const key = `${item.id}@${host}`;
  const [words, setWordsNow] = useState(() => saying.get(key) ?? null);
  const [busy, setBusy] = useState(false);
  const setWords = (w: string | null) => {
    if (w === null) saying.delete(key);
    else saying.set(key, w);
    setWordsNow(w);
  };
  const linked = (id: number | null | undefined) => {
    const to = items.find((i) => i.id === id);
    return to && <a href={itemHash(to.id, host)}>{`#${to.number} ${to.title}`}</a>;
  };
  const answer = async (answer: MeantAnswer) => {
    setBusy(true);
    const sent = await changeItem(item.id, { do: "meant", answer, ...(answer === "no" ? { words: words ?? "" } : {}) }, host);
    setBusy(false);
    if (sent) setWords(null);
  };

  const at = asked(item);
  const filed = linked(item.meant?.item);
  const from = linked(item.not_meant);
  return (
    <>
      {from && <p className="intent-say">You said this of {from}: it wasn't what you meant.</p>}
      {item.meant?.answer === "yes" && <p className="intent-say">You said this is what you meant.</p>}
      {item.meant?.answer === "no" && (
        <p className="intent-say">
          You said this isn't what you meant
          {filed && <> · filed as {filed}</>}
        </p>
      )}
      {at !== null && (
        <section className="intent intent-draft" aria-label="Is this what you meant?">
          <div className="intent-head">
            <span className="accept-tag">Is this what you meant?</span>
            <span className="intent-by">merged {age(at * 1000, now)} ago</span>
          </div>
          {words === null ? (
            <>
              <p className="intent-say">What you agreed is below. Leave this until you've tried it.</p>
              <div className="intent-acts">
                <button className="ghost" disabled={busy} onClick={() => void answer("yes")}>
                  Yes
                </button>
                <button className="ghost" disabled={busy} onClick={() => setWords("")}>
                  No
                </button>
                <button className="ghost" disabled={busy} onClick={() => void answer("dismissed")}>
                  Dismiss
                </button>
              </div>
            </>
          ) : (
            <>
              <label className="field">
                <span className="field-label">What's different from what you meant</span>
                <textarea rows={3} autoFocus value={words} disabled={busy} onChange={(e) => setWords(e.target.value)} />
              </label>
              <p className="intent-say">This becomes a new item linked to #{item.number}, in your words.</p>
              <div className="intent-acts">
                <button className="ghost" disabled={busy} onClick={() => setWords(null)}>
                  Cancel
                </button>
                <button className="primary" disabled={busy || !words.trim()} onClick={() => void answer("no")}>
                  File it
                </button>
              </div>
            </>
          )}
        </section>
      )}
    </>
  );
}
