import { useMemo } from "react";
import { sessionWork } from "../lib/backlog";
import { atWork, needing, onHome } from "../lib/needing";
import { HASH } from "../lib/routes";
import { useApp } from "../store";
import { useAttention } from "./Attention";
import { JustSaid } from "./goOn";
import { MAC } from "./Terminal";

/** Where an Alt+N run ends (#760): who you went past, what else waits, and who is at
 * work. `shown` are the sessions the run went through, `kept` those any run has. */
export function Everyone({ shown, kept, alone }: { shown: number[]; kept: number[]; alone: boolean }) {
  const list = useAttention();
  const sessions = useApp((s) => s.sessions);
  const items = useApp((s) => s.items);
  const boot = useApp((s) => s.boot);
  const waiting = useMemo(() => needing(list, sessions, kept), [list, sessions, kept]);
  const past = waiting.filter((id) => shown.includes(id)).length;
  const more = waiting.length - past;
  const home = onHome(list, waiting);
  const working = atWork(sessions);
  return (
    <div className="everyone">
      <JustSaid />
      <h1 className="home-title">{waiting.length || home ? "That is everyone for now" : "Nothing needs you"}</h1>
      {past > 0 && (
        <p className="everyone-needs">
          You skipped {past}. {past === 1 ? "It still needs" : "They still need"} you.
        </p>
      )}
      {more > 0 && (
        <p className="everyone-needs">
          {more} more {more === 1 ? "needs" : "need"} you now.
        </p>
      )}
      {waiting.length > 0 && (
        <p className="home-sub">
          <kbd>{MAC ? "Option" : "Alt"}+N</kbd> goes through {waiting.length === 1 ? "it" : "them"} again.
        </p>
      )}
      {home > 0 && (
        <p className="home-sub">
          {home} other thing{home === 1 ? " waits" : "s wait"} on Home.
        </p>
      )}
      <p className="home-sub everyone-working">{working.length ? "Still working, and nothing for you to do:" : "Nobody is working."}</p>
      {working.length > 0 && (
        <ul className="everyone-list">
          {working.map((s) => {
            const item = sessionWork(items, boot, s.id).item;
            return (
              <li key={s.id}>
                <span className="everyone-dot" aria-hidden="true" />
                {item && <span className="everyone-number">#{item.number}</span>}
                <span>{item?.title ?? s.name}</span>
              </li>
            );
          })}
        </ul>
      )}
      {alone && (
        <a className="everyone-home" href={HASH.inbox}>
          Home
        </a>
      )}
    </div>
  );
}
