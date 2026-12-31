import { useEffect, useMemo, useRef, useState } from "react";
import { itemSteps, sessionPicture, sessionPictures, stepPicture, useApp } from "../store";
import type { Item, SessionId } from "../proto";
import { age } from "../lib/time";
import { itemHash } from "../lib/routes";
import { merged, mockups, shotSays, shown, type Shot } from "../lib/pictures";
import { Loading } from "./bits";
import { Back } from "./icons";

/** A picture as an `<img>` takes it, or a page's HTML. */
type Loaded = { src: string } | { html: string };

function load(s: Shot, session: SessionId, host: string): Promise<Loaded> {
  if (s.mockup) return stepPicture(s.mockup.item, s.mockup.name, host).then((src) => ({ src }));
  return sessionPicture(session, s.picture ?? 0, host);
}

/** What `session`'s agent showed and the mockups on `item`, the newest first. Asked
 * again when `again` changes. One that can't be listed (an older daemon) is left out. */
export function useShots(session: SessionId, host: string, item: Item | null, again: string): Shot[] {
  const [showed, setShowed] = useState<Shot[]>([]);
  const [mocked, setMocked] = useState<Shot[]>([]);
  const self = `${host}:${session}`;
  useEffect(() => setShowed([]), [self]);
  useEffect(() => {
    let fresh = true;
    sessionPictures(session, host).then(
      (got) => fresh && setShowed(shown(got)),
      () => {},
    );
    return () => {
      fresh = false;
    };
  }, [session, host, again]);
  const id = item?.steps?.mockup ? item.id : null;
  const latest = useRef(item);
  latest.current = item;
  useEffect(() => {
    setMocked((old) => (old.every((s) => s.mockup?.item === id) ? old : []));
    if (id === null) return;
    let fresh = true;
    itemSteps(id, host).then(
      (got) => fresh && latest.current && setMocked(mockups(latest.current, got.steps, got.answers)),
      () => {},
    );
    return () => {
      fresh = false;
    };
  }, [id, host, item?.steps?.count, item?.status]);
  return useMemo(() => merged(showed, mocked), [showed, mocked]);
}

/** One in the list: its picture, or a word for what has none. A link opens itself. */
export function ShotTile({ shot, session, host, current, onOpen }: { shot: Shot; session: SessionId; host: string; current: boolean; onOpen: () => void }) {
  const now = useApp((s) => s.now);
  const box = useRef<HTMLSpanElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  const { key, kind } = shot;
  // Fetched once it's on screen: they're whole pictures, maybe over a phone's network.
  useEffect(() => {
    if (kind !== "picture" || !box.current) return;
    let stale = false;
    const seen = new IntersectionObserver((entries) => {
      if (!entries.some((e) => e.isIntersecting)) return;
      seen.disconnect();
      load(shot, session, host).then(
        (got) => stale || ("src" in got && setSrc(got.src)),
        () => {},
      );
    });
    seen.observe(box.current);
    return () => {
      stale = true;
      seen.disconnect();
    };
  }, [key, kind, session, host]); // eslint-disable-line react-hooks/exhaustive-deps
  const inside = (
    <>
      <span ref={box} className="session-pic-top">
        {src ? <img src={src} alt="" /> : kind === "page" ? "live page" : kind === "link" ? "link" : ""}
      </span>
      <span className="session-pic-says">
        <span className="row-name">{shot.label}</span>
        <span className="row-sub">{shotSays(shot, age(shot.at, now))}</span>
      </span>
    </>
  );
  const name = `session-pic ${current ? "current" : ""}`;
  return kind === "link" ? (
    <a className={name} href={shot.url} target="_blank" rel="noopener noreferrer">
      {inside}
    </a>
  ) : (
    <button className={name} onClick={onOpen}>
      {inside}
    </button>
  );
}

/** One picture or live page, with the others a button away. `all` has no links. */
export function ShotViewer({ shot, all, session, host, full, onFull, onBack, backLabel, onShot }: {
  shot: Shot;
  all: Shot[];
  session: SessionId;
  host: string;
  /** It has the whole window, not the pane. */
  full: boolean;
  onFull: () => void;
  onBack: () => void;
  backLabel: string;
  onShot: (s: Shot) => void;
}) {
  const [got, setGot] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { key } = shot;
  useEffect(() => {
    let live = true;
    setGot(null);
    setError(null);
    load(shot, session, host).then(
      (g) => live && setGot(g),
      (e: Error) => live && setError(e.message),
    );
    return () => {
      live = false;
    };
  }, [key, session, host]); // eslint-disable-line react-hooks/exhaustive-deps
  const at = all.findIndex((s) => s.key === key);
  return (
    <>
      <header className="session-docs-head">
        <button className="icon-btn" aria-label={backLabel} onClick={onBack}>
          <Back />
        </button>
        <span className="session-docs-title" title={shot.label}>
          {shot.label}
        </span>
        <button className="ghost session-docs-full" aria-pressed={full} onClick={onFull}>
          {full ? "Exit full screen" : "Full screen"}
        </button>
      </header>
      {got && "html" in got ? (
        <LivePage key={key} html={got.html} title={shot.label} />
      ) : (
        <div className="session-docs-body">
          {error && <p className="muted session-docs-empty">Couldn't open it: {error}</p>}
          {!got && !error && <Loading rows={6} />}
          {got && <img className="session-pic-view" src={got.src} alt={shot.label} onError={() => setError("it isn't a picture this browser can show")} />}
        </div>
      )}
      <footer className="session-pic-foot">
        <span className="session-pic-about">
          {shot.mockup ? (
            <a className="link" href={itemHash(shot.mockup.item, host)}>
              Open #{shot.mockup.number}
              {shot.mockup.waits ? " to approve" : ""}
            </a>
          ) : (
            shot.kind === "page" && "Live page, no network"
          )}
        </span>
        {all.length > 1 && (
          <>
            <span>
              {at + 1} of {all.length}
            </span>
            <button className="ghost" disabled={at <= 0} onClick={() => onShot(all[at - 1])}>
              Previous
            </button>
            <button className="ghost" disabled={at < 0 || at >= all.length - 1} onClick={() => onShot(all[at + 1])}>
              Next
            </button>
          </>
        )}
      </footer>
    </>
  );
}

/**
 * HTML an agent wrote, running where it can reach nothing: `/picture-frame` is an
 * empty page with an origin of its own and no network, which asks for the text and
 * writes it into itself. The sandbox is in that page's policy too, so it holds
 * wherever the frame is loaded from.
 */
function LivePage({ html, title }: { html: string; title: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      const to = frame.current?.contentWindow;
      // Its origin is opaque, so "*" is the only address it has; the window is it.
      if (to && e.source === to && e.data === "picture-frame") to.postMessage(html, "*");
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [html]);
  return <iframe ref={frame} className="session-page-frame" title={title} sandbox="allow-scripts allow-forms allow-modals" src="/picture-frame" />;
}
