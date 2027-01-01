// After a button's answer (#762): on to the next agent that needs you, but only once
// this one has the answer.
import { useContext, useEffect, useState } from "react";
import type { AnswerOf } from "../proto";
import { HOME, sessionKey } from "../lib/fleet";
import { UpNextContext } from "../lib/needing";
import { answerTold, refresh, refreshHost, toast, useApp } from "../store";

/** How long a page you were moved to leaves taps alone: a second tap meant for the
 * last agent mustn't answer this one. */
const SETTLE_MS = 1_000;
/** How long what you answered is shown. */
const SAID_MS = 4_000;

export interface Answered {
  of: AnswerOf;
  host: string;
  /** The session you answered in; null on an item's own page. */
  session: number | null;
  /** Sessions that don't need you any more, if the list hasn't heard. */
  not?: number[];
  /** What you answered, for the line on the next page. */
  said: string;
  /** Words you typed with it keep you here, as a typed reply does. */
  stay?: boolean;
}

/** Call it once an answer is saved. */
export function useGoOn(): (a: Answered) => Promise<void> {
  const { on } = useContext(UpNextContext);
  return async ({ of, host, session, not = [], said, stay = false }) => {
    const from = location.hash;
    const telling = `${said}. Telling its agent…`;
    const key = session === null ? null : sessionKey(session, host);
    if (key) useApp.setState({ telling: { key }, replied: { key, at: Date.now() } });
    else toast(telling);
    const why = await answerTold(of, host);
    const here = location.hash === from;
    if (key && useApp.getState().telling?.key === key) useApp.setState({ telling: why ? { key, why: `Saved. ${why}` } : null });
    if (why) {
      if (!key || !here) toast(`${said}. ${why}`);
      return;
    }
    await (host === HOME ? refresh() : refreshHost(host));
    if (stay || location.hash !== from) toast(`${said}.`);
    else {
      // It would lie over the next page, which says what you answered itself.
      if (useApp.getState().toast?.text === telling) useApp.setState({ toast: null });
      on(`${said}.`, not);
    }
  };
}

/** Whether you were moved here only just now. */
export function useSettling(): boolean {
  const at = useApp((s) => s.landed);
  const [, again] = useState(0);
  const left = at + SETTLE_MS - Date.now();
  useEffect(() => {
    if (left <= 0) return;
    const t = setTimeout(() => again((n) => n + 1), left);
    return () => clearTimeout(t);
  }, [at]); // eslint-disable-line react-hooks/exhaustive-deps
  return left > 0;
}

/** What you answered on the page before this one, for a moment. The line stays in the
 * page, empty, so that a screen reader hears it fill. */
export function JustSaid() {
  const said = useApp((s) => s.said);
  const [, again] = useState(0);
  const left = said ? said.at + SAID_MS - Date.now() : 0;
  useEffect(() => {
    if (left <= 0) return;
    const t = setTimeout(() => again((n) => n + 1), left);
    return () => clearTimeout(t);
  }, [said]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <p className="just-said" role="status">
      {left > 0 ? said!.text : ""}
    </p>
  );
}
