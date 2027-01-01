import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import type { Doc, SessionFile, SessionId } from "../proto";
import { allDocs, openDoc, readSessionFile } from "../store";
import { HOME } from "../lib/fleet";
import { isText, linked } from "../lib/files";
import { body, resolver, validKey } from "../lib/docs";
import { clock } from "../lib/chat";
import { docHash } from "../lib/routes";
import { newer, useReread } from "../lib/reread";
import { Back } from "./icons";
import { Loading } from "./bits";
import { Markdown } from "./Markdown";
import { ShotTile, ShotViewer } from "./SessionPictures";
import type { Shot } from "../lib/pictures";

/** What the pane shows: a doc by its key, a file of the session's by its path, or a
 * picture by its key. */
export type Reading = { doc: string } | { file: string } | { shot: string };

/** One row of the list: a picture, a doc, or a file. */
type Entry = { shot: Shot } | { doc: Doc } | { file: SessionFile };

const NONE: Shot[] = [];

/**
 * The docs a session wrote, read beside it (backlog #311), and the markdown and
 * text files its branch changed, after what its agent showed (#744): the list, then one, without
 * leaving the session. Beside the chat or terminal on a desktop, over it on a
 * phone. Comments, editing and history stay on the Docs page, a link away.
 * Files are read-only; the daemon checks every one.
 *
 * Keys, while it's open and you aren't typing: j and k pick (in a doc, scroll),
 * Enter reads, Esc goes back to the list, then closes it. In a picture, the left and
 * right arrows go to the others.
 */
export function SessionDocs({
  session,
  host = HOME,
  shots = NONE,
  docs,
  files,
  failed,
  reading,
  onRead,
  onClose,
  onChanges,
}: {
  session: SessionId;
  /** The session's machine: its docs and files are read there. */
  host?: string;
  /** What its agent showed and its item's mockups, newest first. */
  shots?: Shot[];
  /** The session's docs, null while they load. */
  docs: Doc[] | null;
  /** Its markdown and text files, null while they load. */
  files: SessionFile[] | null;
  /** Why they couldn't be listed, if they couldn't. */
  failed: string | null;
  /** What's on show; null for the list. */
  reading: Reading | null;
  onRead: (what: Reading | null) => void;
  onClose: () => void;
  /** C: the session's changes in this pane's place. */
  onChanges: () => void;
}) {
  const [picked, setPicked] = useState(0);
  const list: Entry[] = useMemo(
    () => [...shots.map((shot) => ({ shot })), ...(docs ?? []).map((doc) => ({ doc })), ...(files ?? []).map((file) => ({ file }))],
    [shots, docs, files],
  );
  // A reload with fewer keeps the highlight on one.
  useEffect(() => setPicked((p) => Math.min(p, Math.max(0, list.length - 1))), [list.length]);
  // Back from one goes to the list only when there's a list to go back to.
  const only = list.length === 1 ? entryReading(list[0]) : null;
  const hasList = list.length > 1 || (only !== null && !same(only, reading));
  const [full, setFull] = useState(false);
  const back = () => (full ? setFull(false) : reading !== null && hasList ? onRead(null) : onClose());
  const viewed = reading !== null && "shot" in reading ? reading.shot : null;
  const views = shots.filter((s) => s.kind !== "link");
  const shot = views.find((s) => s.key === viewed) ?? null;
  useEffect(() => {
    if (viewed === null) setFull(false);
  }, [viewed]);
  const step = (by: number) => {
    const to = views[views.findIndex((s) => s.key === viewed) + by];
    if (shot && to) onRead({ shot: to.key });
  };

  const pane = useRef<HTMLElement>(null);
  const latest = useRef({ list, picked, reading, back, step, onRead, onClose, onChanges });
  latest.current = { list, picked, reading, back, step, onRead, onClose, onChanges };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const target = e.target instanceof Element ? e.target : null;
      if (target?.closest("textarea, input, select, [contenteditable]")) return;
      // A sheet over the page ('?') has the keys, Esc above all.
      if (document.querySelector("dialog[open]")) return;
      // Enter on a focused button or link is that control's.
      if (e.key === "Enter" && target?.closest("button, a, [role=button]")) return;
      const { list, picked, reading, back, step, onRead, onClose, onChanges } = latest.current;
      const at = (n: number) => setPicked(Math.max(0, Math.min(list.length - 1, n)));
      const by = (dy: number) => pane.current?.querySelector(".session-docs-body")?.scrollBy({ top: dy });
      let done = true;
      if (e.key === "Escape") back();
      else if (e.key === "D") onClose();
      else if (e.key === "C") onChanges();
      else if (reading !== null && "shot" in reading && (e.key === "ArrowLeft" || e.key === "ArrowRight")) step(e.key === "ArrowLeft" ? -1 : 1);
      else if (reading !== null && (e.key === "j" || e.key === "k")) by(e.key === "j" ? 80 : -80);
      else if (reading === null && e.key === "j") at(picked + 1);
      else if (reading === null && e.key === "k") at(picked - 1);
      else if (reading === null && e.key === "Enter" && list[picked] && "shot" in list[picked] && list[picked].shot.kind === "link") {
        window.open(list[picked].shot.url, "_blank", "noopener,noreferrer");
      } else if (reading === null && e.key === "Enter" && list[picked] && entryReading(list[picked])) {
        onRead(entryReading(list[picked]));
      }
      else done = false;
      if (done) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    };
    // Ahead of the session's own keys, which it stands in for while open.
    window.addEventListener("keydown", onKey, { capture: true });
    return () => window.removeEventListener("keydown", onKey, { capture: true });
  }, []);

  const nShots = shots.length;
  const nDocs = docs?.length ?? 0;
  const loading = docs === null || files === null;
  return (
    <aside ref={pane} className={`session-docs ${full ? "full" : ""}`} aria-label="Docs and files from this session">
      {reading !== null && "doc" in reading ? (
        <Reader
          docKey={reading.doc}
          host={host}
          onBack={back}
          backLabel={hasList ? "Back to this session's docs" : "Close"}
          onRead={(key) => onRead({ doc: key })}
        />
      ) : reading !== null && "shot" in reading ? (
        shot ? (
          <ShotViewer
            shot={shot}
            all={views}
            session={session}
            host={host}
            full={full}
            onFull={() => setFull((f) => !f)}
            onBack={back}
            backLabel={full ? "Exit full screen" : hasList ? "Back to this session's docs" : "Close"}
            onShot={(s) => onRead({ shot: s.key })}
          />
        ) : (
          <>
            <header className="session-docs-head">
              <button className="icon-btn" aria-label={list.length ? "Back to this session's docs" : "Close"} onClick={() => (list.length ? onRead(null) : onClose())}>
                <Back />
              </button>
            </header>
            <div className="session-docs-body">
              <p className="muted session-docs-empty">That picture isn't here any more.</p>
            </div>
          </>
        )
      ) : reading !== null ? (
        <FileReader
          session={session}
          host={host}
          path={reading.file}
          onBack={back}
          backLabel={hasList ? "Back to this session's docs" : "Close"}
          onRead={(path) => onRead({ file: path })}
        />
      ) : (
        <>
          <header className="session-docs-head">
            <button className="icon-btn" aria-label="Close" onClick={onClose}>
              <Back />
            </button>
            <span className="session-docs-title">From this session</span>
          </header>
          <div className="session-docs-body">
            {failed && docs === null && <p className="muted session-docs-empty">Couldn't list them: {failed}</p>}
            {loading && !failed && <Loading rows={3} />}
            {!loading && list.length === 0 && (
              <p className="muted session-docs-empty">
                This session hasn't written a doc, shown a picture or changed a markdown file yet. Agents write docs with{" "}
                <code>valk doc write</code> and show pictures with <code>valk show</code>.
              </p>
            )}
            {nShots > 0 && (
              <>
                <h3 className="session-docs-section first">Pictures and mockups</h3>
                <div className="session-pics">
                  {shots.map((s, i) => (
                    <ShotTile key={s.key} shot={s} session={session} host={host} current={i === picked} onOpen={() => onRead({ shot: s.key })} />
                  ))}
                </div>
              </>
            )}
            {[0, 1].map((part) => {
              const rows = list
                .map((entry, i) => ({ entry, i }))
                .filter(({ i }) => i >= nShots && (part === 0 ? i < nShots + nDocs : i >= nShots + nDocs));
              if (!rows.length) return null;
              return (
                <div key={part}>
                  {part === 0 && nShots > 0 && <h3 className="session-docs-section">Docs</h3>}
                  {part === 1 && <h3 className="session-docs-section">Files on its branch</h3>}
                  <div className="list">
                    {rows.map(({ entry, i }) =>
                      "doc" in entry ? (
                        <button
                          key={entry.doc.key || entry.doc.path}
                          className={`row doc-row ${i === picked ? "current" : ""}`}
                          disabled={!entry.doc.key}
                          onClick={() => entry.doc.key && onRead({ doc: entry.doc.key })}
                        >
                          <span className="tag">{entry.doc.kind}</span>
                          <span className="row-main">
                            <span className="row-name">{entry.doc.title || entry.doc.path}</span>
                            <span className="row-sub">{clock(entry.doc.created)}</span>
                          </span>
                        </button>
                      ) : "shot" in entry ? null : (
                        <button
                          key={`file:${entry.file.path}`}
                          className={`row doc-row ${i === picked ? "current" : ""}`}
                          onClick={() => onRead({ file: entry.file.path })}
                        >
                          <span className="tag">{isText(entry.file.path) ? "text" : "md"}</span>
                          <span className="row-main">
                            <span className="row-name">{entry.file.path}</span>
                            {entry.file.modified != null && (
                              <span className="row-sub">{clock(new Date(entry.file.modified * 1000).toISOString())}</span>
                            )}
                          </span>
                        </button>
                      ),
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </>
      )}
    </aside>
  );
}

function entryReading(e: Entry): Reading | null {
  if ("shot" in e) return e.shot.kind === "link" ? null : { shot: e.shot.key };
  if ("file" in e) return { file: e.file.path };
  return e.doc.key ? { doc: e.doc.key } : null;
}

function same(a: Reading | null, b: Reading | null): boolean {
  if (!a || !b) return a === b;
  if ("shot" in a) return "shot" in b && a.shot === b.shot;
  return "doc" in a ? "doc" in b && a.doc === b.doc : "file" in b && a.file === b.file;
}

/**
 * One of the session's files, read-only. Markdown renders like
 * a doc, and a relative link to another markdown file opens it here, subject to
 * the daemon's checks again. A `.txt` file shows as preformatted text.
 */
function FileReader({
  session,
  host,
  path,
  onBack,
  backLabel,
  onRead,
}: {
  session: SessionId;
  host: string;
  path: string;
  onBack: () => void;
  backLabel: string;
  onRead: (path: string) => void;
}) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    setText(null);
    setError(null);
    readSessionFile(session, path, host).then(
      (got) => {
        if (!live) return;
        setText(got.text);
        scroller.current?.scrollTo({ top: 0 });
      },
      (e: Error) => live && setError(e.message),
    );
    return () => {
      live = false;
    };
  }, [session, host, path]);
  useReread(`${host} ${session} ${path}`, text !== null, () => readSessionFile(session, path, host), (got) => setText(got.text));

  const rel = useMemo(() => (href: string) => linked(path, href), [path]);
  const onClick = (e: MouseEvent) => {
    const a = (e.target as HTMLElement).closest<HTMLAnchorElement>("a.md-rel");
    const to = a?.dataset.path;
    if (to) {
      e.preventDefault();
      onRead(to);
    }
  };
  const name = path.split("/").pop() || path;

  return (
    <>
      <header className="session-docs-head">
        <button className="icon-btn" aria-label={backLabel} onClick={onBack}>
          <Back />
        </button>
        <span className="session-docs-title" title={path}>
          {name}
        </span>
      </header>
      <div ref={scroller} className="session-docs-body" onClick={onClick}>
        {error && <p className="muted session-docs-empty">Couldn't open it: {error}</p>}
        {text === null && !error && <Loading rows={6} />}
        {text !== null && (
          <>
            <div className="doc-meta">
              <span className="tag">{isText(path) ? "text" : "md"}</span>
              <span className="doc-path">{path}</span>
            </div>
            {isText(path) ? <pre className="session-file-text">{text}</pre> : <Markdown text={text} rel={rel} />}
          </>
        )}
      </div>
    </>
  );
}

/** One doc, read-only. A `[[wikilink]]` in it opens its doc here too. */
function Reader({
  docKey,
  host,
  onBack,
  backLabel,
  onRead,
}: {
  docKey: string;
  host: string;
  onBack: () => void;
  backLabel: string;
  onRead: (key: string) => void;
}) {
  const [doc, setDoc] = useState<Doc | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [all, setAll] = useState<Doc[]>([]);
  const scroller = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    setDoc(null);
    setError(null);
    if (!validKey(docKey)) {
      setError("That isn't a doc.");
      return;
    }
    openDoc(docKey, host).then(
      (d) => {
        if (!live) return;
        setDoc(d);
        scroller.current?.scrollTo({ top: 0 });
      },
      (e: Error) => live && setError(e.message),
    );
    return () => {
      live = false;
    };
  }, [docKey, host]);
  useReread(`${host} ${docKey}`, doc !== null, () => openDoc(docKey, host), (d) => setDoc((old) => newer(old, d)));
  // Wikilinks resolve against every doc, as on the Docs page; fetched once.
  useEffect(() => {
    let live = true;
    void allDocs(host).then((got) => live && got && setAll(got.docs));
    return () => {
      live = false;
    };
  }, [host]);

  const wiki = useMemo(() => resolver(all), [all]);
  const text = useMemo(() => (doc?.text ? body(doc.text) : ""), [doc]);
  // A wikilink's href is the Docs page's; beside the session it opens here.
  const onClick = (e: MouseEvent) => {
    const a = (e.target as HTMLElement).closest<HTMLAnchorElement>("a.md-wiki");
    const key = a && decodeURIComponent(a.hash.split("/").pop() ?? "");
    if (key && validKey(key)) {
      e.preventDefault();
      onRead(key);
    }
  };

  return (
    <>
      <header className="session-docs-head">
        <button className="icon-btn" aria-label={backLabel} onClick={onBack}>
          <Back />
        </button>
        <span className="session-docs-title">{doc?.title || "Doc"}</span>
        <a className="link session-docs-full" href={docHash(docKey, host)}>
          Open in Docs
        </a>
      </header>
      <div ref={scroller} className="session-docs-body" onClick={onClick}>
        {error && <p className="muted session-docs-empty">Couldn't open it: {error}</p>}
        {!doc && !error && <Loading rows={6} />}
        {doc && (
          <>
            <div className="doc-meta">
              <span className="tag">{doc.kind}</span>
              {doc.by && <span>{doc.by === "human" ? "you" : doc.by}</span>}
              {doc.created && <span>{clock(doc.created)}</span>}
              <span className="doc-path">{doc.path}</span>
            </div>
            <Markdown text={text} wiki={wiki} />
          </>
        )}
      </div>
    </>
  );
}
