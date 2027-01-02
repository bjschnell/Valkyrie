import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { stateLabel, program, type Doc, type SessionFile } from "../proto";
import { closeOut as offered } from "../lib/wrap";
import { fitText } from "../lib/fitText";
import { adoptable, sessionWork, shippedCheckout, shipWarnings } from "../lib/backlog";
import { HASH, chatHash } from "../lib/routes";
import { goBack, leaveClosed, useOrigin } from "../lib/origin";
import { movedFrom } from "../lib/moves";
import { MoveChatDialog } from "./MoveChat";
import { choiceTone } from "../lib/choices";
import { answeringLabel } from "../lib/answering";
import { oneTap } from "../lib/answers";
import { composing, type Key } from "../lib/keys";
import { age } from "../lib/time";
import { HostTag } from "./Connections";
import { HOME, sessionHash, sessionKey } from "../lib/fleet";
import { adoptSession, answer, bootOn, findSession, itemsOn, sessionsOn, closeOut, kill, openChoices, openQuestion, rename, sendFile, sendKey, sendMessage, sessionDocs, sessionFiles, setWatch, shipHere, tellHalfWritten, toast, useApp } from "../store";
import { Back, Clip, Diff, Dots, Grid, Page, Send, Wrap } from "./icons";
import { standing } from "../lib/stand";
import { ConnectionPill, StateIcon } from "./bits";
import { ChatView } from "./Chat";
import { MicButton } from "./Mic";
import { ScreenView, useDesktop, useMedia, useWide } from "./Terminal";
import { usePageKeys } from "../lib/pageKeys";
import { sessionDock } from "../lib/sessionDock";
import { takeReply } from "../lib/reply";
import { DocOpener, FileOpener, type FileLinks } from "./docRefs";
import type { TermLink } from "../lib/termLinks";
import { SessionDocs, type Reading } from "./SessionDocs";
import { useShots } from "./SessionPictures";
import { SessionDiff } from "./SessionDiff";
import { BackTo } from "./BackTo";
import { JustSaid } from "./goOn";
import { SessionWork } from "./SessionWork";
import { SessionAsks } from "./Asks";
import { ReentryCard } from "./ReentryCard";
import { Slot } from "../lib/slot";

const VIEW_KEY = "valk.view";
const MODE_KEY = "valk.mode";
/** By `sessionKey`: every machine numbers its sessions from 1. */
const DRAFT_KEY = (session: string) => `valk.draft.${session}`;

type Mode = "chat" | "terminal";

/** The pane beside the session: its docs (what's on show in them), or its changes. */
type Beside = { pane: { reading: Reading | null } | null; changes: boolean };

/** The pane open beside the session, for the view mounted when the window
 * crosses the phone width to keep it open (#329). */
const besideKept = new Slot<Beside>();

/** Chat when the session has an agent conversation, unless you chose the terminal. */
function savedMode(): Mode {
  try {
    return localStorage.getItem(MODE_KEY) === "terminal" ? "terminal" : "chat";
  } catch {
    return "chat";
  }
}

/** Reflowed on a phone (lines wrap at its width), the exact grid on a wide screen. */
function defaultView(): "reflow" | "grid" {
  const saved = localStorage.getItem(VIEW_KEY);
  if (saved === "reflow" || saved === "grid") return saved;
  return window.innerWidth < 760 ? "reflow" : "grid";
}

/** `host`: the session's machine; home unless said. Another
 * host's session has its screen, chat, docs, answers, changes and uploads
 * (#494), and Watch, its work card, close-out and Add to the backlog, all on
 * its own host (#507). */
export function SessionView({ id, host = HOME }: { id: number; host?: string }) {
  // Which session this is: its number alone may be another machine's too.
  const self = sessionKey(id, host);
  const info = useApp((s) => findSession(s, id, host));
  const far = host !== HOME;
  const canAdopt = useApp((s) => !!info && adoptable(info, itemsOn(s, host), bootOn(s, host)));
  const screen = useApp((s) => s.screen);
  const exited = useApp((s) => s.exited);
  const now = useApp((s) => s.now);
  const [view, setView] = useState(defaultView);
  const [chosen, setChosen] = useState(savedMode);
  const [menu, setMenu] = useState(false);
  // Move to a project (#497), open over a chat.
  const [moving, setMoving] = useState(false);
  const sessions = useApp((s) => sessionsOn(s, host));
  // The name while you're editing it; null when you aren't.
  const [naming, setNaming] = useState<string | null>(null);
  const cancelled = useRef(false);
  const namingFor = useRef(self);
  const startNaming = () => {
    cancelled.current = false;
    namingFor.current = self;
    setNaming(info?.name ?? "");
  };
  // Beside the session list this view stays up from one session to the next:
  // a menu or a half-typed name belongs to the session it was opened on.
  useEffect(() => {
    setMenu(false);
    setNaming(null);
  }, [self]);
  const wide = useWide();
  const origin = useOrigin();
  const scroller = useRef<HTMLDivElement>(null);
  const composer = useRef<HTMLTextAreaElement>(null);
  const choices = useMemo(() => openChoices(screen), [screen]);
  // What they answer: the screen's own words, else the daemon's line for the wait.
  const onScreen = useMemo(() => openQuestion(screen), [screen]);
  const question = onScreen ?? (info?.status.state === "needs_input" ? info.status.summary : null);
  // Answered in the catch-up (#762); the dock keeps the ones to write in, and every one
  // where there's no catch-up.
  const taken = useMemo(() => oneTap(exited ? undefined : info, choices), [info, exited, choices]);
  const docked = useMemo(() => choices.filter((c) => !taken.includes(c)), [choices, taken]);
  const sent = useApp((s) => answeringLabel(s.answering[self], choices, info?.status.seq));
  const state = exited || info?.exited != null ? "exited" : (info?.status.state ?? "idle");
  const { look, word } = info && state !== "exited" ? standing(info) : { look: state, word: stateLabel(state) };
  const hasChat = !!info?.chat;
  // A chat (#452) opens in Chat whatever you last chose for work; Terminal is
  // a tab away, for this visit.
  const isChat = info?.kind === "chat";
  const [chatChosen, setChatChosen] = useState<Mode>("chat");
  useEffect(() => setChatChosen("chat"), [self]);
  const mode: Mode = hasChat ? (isChat ? chatChosen : chosen) : "terminal";
  const desktop = useDesktop();
  // The keyboard is the session's: you clicked into the terminal at desktop width.
  const [typing, setTyping] = useState(false);
  const live = !exited && info?.exited == null;
  // A live chat on this host moves to a project (#497).
  const canMove = isChat && live && !far && hasChat;
  // The docs this session wrote, and the pane they're read in beside it (#311):
  // null when it's shut, else the doc on show by key, or null for the list.
  const [docs, setDocs] = useState<Doc[] | null>(null);
  const [docsFailed, setDocsFailed] = useState<string | null>(null);
  const [pane, setPane] = useState<Beside["pane"]>(() => besideKept.get(self)?.pane ?? null);
  // Its markdown and text files, and what the daemon said of
  // each path mentioned in its chat: the file it names, or null when refused.
  const [files, setFiles] = useState<SessionFile[] | null>(null);
  const [passing, setPassing] = useState<ReadonlyMap<string, TermLink | null>>(new Map());
  // Mentions are asked about in a batch, each path once per session.
  const asked = useRef(new Set<string>());
  const waiting = useRef<string[]>([]);
  const selfRef = useRef(self);
  selfRef.current = self;
  const status = useApp((s) => s.status);
  const turn = info?.status.state;
  // Its changes, in the same place instead (#314): one pane beside it at a time.
  const [changes, setChanges] = useState(() => besideKept.get(self)?.changes ?? false);
  // Another session closes it; mounting again on this one doesn't.
  const paneFor = useRef(self);
  useEffect(() => {
    if (paneFor.current === self) return;
    paneFor.current = self;
    setPane(null);
    setChanges(false);
  }, [self]);
  useEffect(() => besideKept.keep(self, { pane, changes }), [self, pane, changes]);
  // Docs opened any way (D, a mention, a file link) take its place.
  useEffect(() => {
    if (pane) setChanges(false);
  }, [pane]);
  useEffect(() => {
    setDocs(null);
    setDocsFailed(null);
    setFiles(null);
    setPassing(new Map());
    asked.current = new Set();
  }, [self]);
  // Asked again as its turns go by, and when the pane opens: a doc it just wrote shows.
  const paneOpen = pane !== null;
  useEffect(() => {
    if (status !== "open") return;
    let fresh = true;
    sessionDocs(id, host).then(
      (ds) => {
        if (!fresh) return;
        setDocs(ds);
        setDocsFailed(null);
      },
      // A list it had stays; with none, the pane says why.
      (e: Error) => fresh && setDocsFailed(e.message),
    );
    sessionFiles(id, [], host).then(
      (got) => fresh && setFiles(got.files),
      (e: Error) => fresh && setDocsFailed(e.message),
    );
    return () => {
      fresh = false;
    };
  }, [id, host, status, turn, paneOpen]);
  const items = useApp((s) => itemsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const item = useMemo(() => sessionWork(items, boot, id).item, [items, boot, id]);
  // `shown` moves with each picture its agent shows, mid-turn too.
  const shots = useShots(id, host, item, `${status} ${turn} ${paneOpen} ${info?.shown ?? ""}`);
  const nShots = shots.length;
  const askFiles = useCallback(
    (paths: string[]) => {
      const fresh = paths.filter((p) => !asked.current.has(p));
      if (!fresh.length) return;
      fresh.forEach((p) => asked.current.add(p));
      const first = waiting.current.length === 0;
      waiting.current.push(...fresh);
      if (!first) return;
      const askedFor = self;
      setTimeout(() => {
        const all = waiting.current.splice(0);
        // The daemon checks at most 100 a request.
        for (let at = 0; at < all.length; at += 100) {
          const check = all.slice(at, at + 100);
          sessionFiles(id, check, host).then(
            (got) =>
              setPassing((old) => {
                if (askedFor !== selfRef.current) return old;
                const next = new Map(old);
                check.forEach((p) => next.set(p, null));
                got.passing.forEach((m) => next.set(m.given, m.doc ? { doc: m.doc } : { file: m.path }));
                return next;
              }),
            // Asked again next time it's mentioned.
            () => check.forEach((p) => asked.current.delete(p)),
          );
        }
      }, 50);
    },
    [self], // eslint-disable-line react-hooks/exhaustive-deps
  );
  const fileLinks: FileLinks = useMemo(
    () => ({ passing, ask: askFiles, open: (path) => setPane({ reading: { file: path } }) }),
    [passing, askFiles],
  );
  const nFiles = files?.length ?? 0;
  const nDocs = docs?.length ?? 0;
  const toggleChanges = () => {
    setPane(null);
    setChanges((c) => !c);
  };
  // Just one thing to show: straight to it.
  const docsPane = (): Beside["pane"] => {
    if (nShots === 1 && nDocs + nFiles === 0 && shots[0].kind !== "link") return { reading: { shot: shots[0].key } };
    if (nShots > 0) return { reading: null };
    if (nDocs === 1 && nFiles === 0 && docs?.[0].key) return { reading: { doc: docs[0].key } };
    if (nDocs === 0 && nFiles === 1 && files) return { reading: { file: files[0].path } };
    return { reading: null };
  };
  const toggleDocs = () => setPane((p) => (p ? null : docsPane()));
  // D in the changes pane, C in the docs pane: the other one, in its place (#330).
  const docsInstead = () => {
    setChanges(false);
    setPane(docsPane());
  };
  const changesInstead = () => {
    setPane(null);
    setChanges(true);
  };
  const keyboard = typing && mode === "terminal" && live && desktop;
  const mouse = useMedia("(pointer: fine)");
  const dock = sessionDock(mode, desktop, !mouse);
  // The answer panel is under the chat, saying what it waits for.
  const asking = !exited && dock.choices && choices.length > 0;
  // What its agent asks you to accept folds to a line while you write (#745); a phone's
  // keyboard leaves no room for both, so there it does as soon as the box has it.
  const [writing, setWriting] = useState(false);
  useEffect(() => setWriting(false), [self, mode]);
  const wrote = (e: { target: EventTarget }) => setWriting(e.target === composer.current && (!mouse || !!composer.current?.value));
  const asks = <SessionAsks id={id} host={host} folded={writing || asking || keyboard} onDoc={(key) => setPane({ reading: { doc: key } })} />;
  // The chat, a window gone narrow or a program gone: it starts again with a
  // click, never by itself. It does follow you to another session's terminal
  // (Alt-J), where a click on the list has already given it back.
  useEffect(() => setTyping(false), [mode, desktop, live]);
  // Opened from a line of the away digest (#358): straight to the reply box.
  useEffect(() => {
    if (!info || !takeReply(id, host)) return;
    requestAnimationFrame(() => (dock.composer ? composer.current?.focus() : live && setTyping(true)));
  }, [self, info === undefined]); // eslint-disable-line react-hooks/exhaustive-deps

  const choose = (next: Mode) => {
    if (isChat) return setChatChosen(next);
    try {
      localStorage.setItem(MODE_KEY, next);
    } catch {
      /* remembered for this visit only */
    }
    setChosen(next);
  };

  // Keys on a desktop keyboard, vim-style, when you aren't typing.
  // A key moved it, so it jumps (#198).
  const by = (dy: number) => scroller.current?.scrollBy({ top: dy });
  const scrollTo = (top: number | "end") => () => {
    const el = scroller.current;
    el?.scrollTo({ top: top === "end" ? el.scrollHeight : top });
  };
  // In the terminal every key is the program's, these included.
  usePageKeys(
    "session",
    {
      j: () => by(80),
      k: () => by(-80),
      g: scrollTo(0),
      G: scrollTo("end"),
      // Where the terminal has the whole pane, it is where you type.
      i: () => (dock.composer ? composer.current?.focus() : live && setTyping(true)),
      t: () => hasChat && choose(mode === "chat" ? "terminal" : "chat"),
      r: () => (location.hash = sessionHash(id, host, true)),
      f: () => info && void setWatch(id, info.board == null, host),
      D: toggleDocs,
      C: toggleChanges,
      m: () => canMove && setMoving(true),
      q: () => (origin ? goBack(origin) : (location.hash = "#/")),
    },
    // The docs or changes pane, when open, has the keys (SessionDocs, SessionDiff),
    // but for f, which is the session's either way.
    { off: (key) => keyboard || moving || ((paneOpen || changes) && key !== "f") },
  );
  // Ctrl+D and Ctrl+U page through it (listed by hand in lib/shortcuts.ts).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (keyboard || !e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
      if ((e.target as HTMLElement).closest("textarea, input, [contenteditable]")) return;
      if (e.key === "d" || e.key === "u") {
        e.preventDefault();
        by(((scroller.current?.clientHeight ?? 400) / 2) * (e.key === "d" ? 1 : -1));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const from = info ? movedFrom(info, sessions) : null;

  const toggleView = () => {
    const next = view === "reflow" ? "grid" : "reflow";
    localStorage.setItem(VIEW_KEY, next);
    setView(next);
  };

  return (
    <div className="page session">
      <header className="topbar">
        {origin && desktop ? (
          <BackTo origin={origin} />
        ) : (
          <button className="icon-btn" aria-label="Back" onClick={() => (!wide && history.length > 1 ? history.back() : (location.hash = isChat ? HASH.chat : "#/"))}>
            <Back />
          </button>
        )}
        <div className="title">
          {naming === null ? (
            <h1>
              <button className="title-name" title="Rename" onClick={startNaming}>
                {info?.name ?? `#${id}`}
              </button>
            </h1>
          ) : (
            <input
              className="title-edit"
              aria-label="Session name"
              placeholder="Blank: its folder's name"
              autoFocus
              value={naming}
              onChange={(e) => setNaming(e.target.value)}
              onFocus={(e) => e.target.select()}
              // Enter or tapping away saves (a phone's usual way out); Esc doesn't.
              onBlur={() => {
                // A name typed for another session isn't this one's.
                if (namingFor.current !== self) return setNaming(null);
                if (!cancelled.current && naming !== (info?.name ?? "")) void rename(id, naming.trim() || null, host);
                setNaming(null);
              }}
              onKeyDown={(e) => {
                if (composing(e)) return;
                if (e.key === "Enter") e.currentTarget.blur();
                else if (e.key === "Escape") {
                  cancelled.current = true;
                  setNaming(null);
                }
              }}
            />
          )}
          <div className="title-sub">
            <StateIcon state={look} word={word} />
            <HostTag host={host} />
            {info ? program(info) : ""} · {word}
            {info && <span className="muted"> · {age(info.status.since_ms, now)}</span>}
            {from && (
              <span className="muted">
                {" · from chat "}
                {from.chat !== null ? <a href={chatHash(from.chat, host)}>'{from.name}'</a> : `'${from.name}'`}
              </span>
            )}
          </div>
        </div>
        <ConnectionPill />
        {canMove && (
          <button className="ghost move-btn" title="Start this as work in a repo (m)" onClick={() => setMoving(true)}>
            {wide ? "Move to a project" : "Move"}
          </button>
        )}
        {(paneOpen || nShots + nDocs + nFiles > 0) && (
          <button
            className={`icon-btn docs-btn ${paneOpen ? "lit" : ""}`}
            aria-label={`Docs and files from this session (${nShots + nDocs + nFiles})`}
            aria-pressed={paneOpen}
            title="Docs and files from this session (D)"
            onClick={toggleDocs}
          >
            <Page />
            <span className="docs-btn-n">{nShots + nDocs + nFiles}</span>
          </button>
        )}
        {/* Beside the session only where there's room for both; a phone has
            the Review page in the menu, which this pane would only repeat. */}
        {(wide || changes) && (
          <button
            className={`icon-btn ${changes ? "lit" : ""}`}
            aria-label="Changes in this session"
            aria-pressed={changes}
            title="Changes in this session (C)"
            onClick={toggleChanges}
          >
            <Diff />
          </button>
        )}
        {mode === "terminal" && (
          <button className="icon-btn" aria-label={view === "reflow" ? "Show the grid" : "Reflow"} onClick={toggleView}>
            {view === "reflow" ? <Grid /> : <Wrap />}
          </button>
        )}
        <button className="icon-btn" aria-label="Session menu" onClick={() => setMenu((m) => !m)}>
          <Dots />
        </button>
        {menu && (
          <SessionMenu
            id={id}
            host={host}
            agent={info ? program(info) : ""}
            watched={info?.board != null}
            canAdopt={canAdopt}
            onRename={startNaming}
            onClose={() => setMenu(false)}
          />
        )}
      </header>

      {moving && info && <MoveChatDialog chat={info} onClose={() => setMoving(false)} />}

      <JustSaid />
      <SessionWork key={self} session={id} host={host} prompt={{ options: taken, all: choices, question: taken.length && dock.choices ? question : null }} />

      {hasChat && (
        <div className="modes" role="tablist">
          {(["chat", "terminal"] as const).map((m) => (
            <button key={m} role="tab" aria-selected={mode === m} className={mode === m ? "on" : ""} onClick={() => choose(m)}>
              {m === "chat" ? "Chat" : "Terminal"}
            </button>
          ))}
        </div>
      )}

      <DocOpener.Provider value={(key) => setPane({ reading: { doc: key } })}>
      <FileOpener.Provider value={fileLinks}>
        <div className={`session-main ${paneOpen || changes ? "with-docs" : ""}`}>
          {mode === "chat" ? (
            <ChatView info={info} host={host} scroller={scroller} asking={asking} onTerminal={() => choose("terminal")} />
          ) : (
            <ScreenView view={view} scroller={scroller} typing={typing} onTyping={setTyping} live={live} />
          )}
          {pane && (
            <SessionDocs
              session={id}
              host={host}
              shots={shots}
              docs={docs}
              files={files}
              failed={docsFailed}
              reading={pane.reading}
              onRead={(what) => setPane({ reading: what })}
              onClose={() => setPane(null)}
              onChanges={changesInstead}
            />
          )}
          {changes && !pane && <SessionDiff session={id} host={host} turn={turn} onClose={() => setChanges(false)} onDocs={docsInstead} />}
          {/* Over the top of the screen, never pushing it down: a session
              sized to its pane would be resized just to show it. */}
          <ReentryCard key={self} id={id} host={host} />
          {/* The terminal has the whole pane: over it too, for the same reason. */}
          {live && !dock.composer && <div className="asks-over">{asks}</div>}
        </div>
      </FileOpener.Provider>
      </DocOpener.Provider>

      {exited && (
        <div className="banner">
          Exited{exited.code !== null ? ` with code ${exited.code}` : ""}.
        </div>
      )}

      {!exited && (dock.composer || dock.keybar || asking) && (
        <footer className="dock chat-dock" onFocus={wrote} onInput={wrote} onBlur={() => setWriting(false)}>
          {dock.composer && asks}
          {asking && !taken.length && question && (
            <p className="dock-question" id="dock-question">
              {question}
            </p>
          )}
          {asking && docked.length > 0 && (
            <div
              className={`choices dock-choices ${sent !== null ? "answering" : ""}`}
              role="group"
              aria-labelledby={question && !taken.length ? "dock-question" : undefined}
              aria-label={taken.length ? "Answer in your own words" : undefined}
              aria-busy={sent !== null}
            >
              {docked.map((c, i) => (
                <button
                  key={i}
                  className={`choice ${choiceTone(c.label, choices.indexOf(c), info?.status.ask)} ${c.selected ? "selected" : ""} ${sent === c.label ? "sent" : ""}`}
                  disabled={sent !== null}
                  onClick={() => void answer(id, choices, c, host)}
                >
                  {c.n !== undefined && <span className="choice-n">{c.n}</span>}
                  {c.label}
                </button>
              ))}
            </div>
          )}
          {dock.keybar && <KeyBar />}
          {dock.composer && <Composer key={self} session={self} area={composer} />}
        </footer>
      )}
    </div>
  );
}

const KEYS: [Key, string][] = [
  ["esc", "esc"],
  ["tab", "⇥"],
  ["shift_tab", "⇧⇥"],
  ["up", "↑"],
  ["down", "↓"],
  ["left", "←"],
  ["right", "→"],
  ["ctrl_c", "^C"],
  ["enter", "⏎"],
];

/** Keys a phone keyboard lacks. Esc stops an agent's turn; ⇧⇥ cycles Claude's modes. */
function KeyBar() {
  return (
    <div className="keybar">
      {KEYS.map(([key, label]) => (
        <button
          key={key}
          className={`key key-${key}`}
          // Keep the phone keyboard up while tapping keys.
          onPointerDown={(e) => e.preventDefault()}
          onClick={() => {
            navigator.vibrate?.(5);
            sendKey(key);
          }}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

/** A file picked for the next message: sending until it has a path on the machine. */
interface Attachment {
  key: number;
  name: string;
  path: string | null;
}

let attachmentKey = 0;

function Composer({ session, area }: { session: string; area: RefObject<HTMLTextAreaElement | null> }) {
  const [text, setText] = useState(() => localStorage.getItem(DRAFT_KEY(session)) ?? "");
  const [files, setFiles] = useState<Attachment[]>([]);
  const picker = useRef<HTMLInputElement>(null);
  const sending = files.some((f) => f.path === null);
  const ready = files.flatMap((f) => (f.path ? [f.path] : []));

  // A draft survives the app being closed mid-sentence.
  useEffect(() => {
    if (text) localStorage.setItem(DRAFT_KEY(session), text);
    else localStorage.removeItem(DRAFT_KEY(session));
  }, [session, text]);
  useEffect(tellHalfWritten, [session, !text]);

  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    fitText(el, 160);
  }, [text, area]);

  // Each file goes up as soon as it's picked, so Send only waits on the last one.
  const attach = (picked: Iterable<File>) => {
    for (const file of picked) {
      const key = ++attachmentKey;
      setFiles((fs) => [...fs, { key, name: file.name || "image.png", path: null }]);
      sendFile(file).then(
        (path) => setFiles((fs) => fs.map((f) => (f.key === key ? { ...f, path } : f))),
        (e: Error) => {
          setFiles((fs) => fs.filter((f) => f.key !== key));
          toast(`${file.name}: ${e.message}`);
        },
      );
    }
  };

  const send = () => {
    if (sending) return;
    if (sendMessage(text, ready)) {
      setText("");
      setFiles([]);
    }
  };
  return (
    <>
      {files.length > 0 && (
        <div className="attachments">
          {files.map((f) => (
            <span key={f.key} className={`attachment ${f.path ? "" : "sending"}`}>
              {f.path === null && <span className="spin" />}
              <span className="attachment-name">{f.name}</span>
              <button
                type="button"
                aria-label={`Remove ${f.name}`}
                onClick={() => setFiles((fs) => fs.filter((x) => x.key !== f.key))}
              >
                ×
              </button>
            </span>
          ))}
        </div>
      )}
      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
        onDragOver={(e) => {
          if (e.dataTransfer.types.includes("Files")) e.preventDefault();
        }}
        onDrop={(e) => {
          if (!e.dataTransfer.files.length) return;
          e.preventDefault();
          attach(e.dataTransfer.files);
        }}
      >
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            if (e.target.files) attach(e.target.files);
            e.target.value = "";
          }}
        />
        <button
          type="button"
          className="attach"
          aria-label="Attach files"
          onPointerDown={(e) => e.preventDefault()}
          onClick={() => picker.current?.click()}
        >
          <Clip />
        </button>
        <textarea
          ref={area}
          rows={1}
          value={text}
          placeholder="Message the session"
          enterKeyHint="send"
          onChange={(e) => setText(e.target.value)}
          onPaste={(e) => {
            // A screenshot or a copied file; text pastes as usual.
            if (!e.clipboardData.files.length) return;
            e.preventDefault();
            attach(e.clipboardData.files);
          }}
          onKeyDown={(e) => {
            // A desktop keyboard sends with Enter (Shift-Enter for a new line);
            // a phone's return key adds a line, its send button sends.
            if (e.key === "Enter" && !e.shiftKey && !composing(e) && window.matchMedia("(pointer: fine)").matches) {
              e.preventDefault();
              send();
            }
            // Back to the keys above; the draft stays.
            if (e.key === "Escape" && !composing(e)) area.current?.blur();
          }}
        />
        <MicButton value={text} onChange={setText} />
        <button className="send" aria-label="Send" disabled={sending || (!text.trim() && ready.length === 0)}>
          <Send />
        </button>
      </form>
    </>
  );
}

function SessionMenu({
  id,
  host,
  agent,
  watched,
  canAdopt,
  onRename,
  onClose,
}: {
  id: number;
  host: string;
  agent: string;
  /** You watch it (#378). */
  watched: boolean;
  /** It can be written down as a backlog item that follows it (`adoptable`). */
  canAdopt: boolean;
  onRename: () => void;
  onClose: () => void;
}) {
  const origin = useOrigin();
  // The row that asks for a second tap.
  const [sure, setSure] = useState<"ship" | "close" | null>(null);
  const items = useApp((s) => itemsOn(s, host));
  const boot = useApp((s) => bootOn(s, host));
  const info = useApp((s) => findSession(s, id, host));
  const item = useMemo(() => sessionWork(items, boot, id).item, [items, boot, id]);
  const shippable = item && item.status !== "shipped" && item.status !== "dropped" ? item : null;
  // From the toast, which outlives this page: it only leaves the session if you're on it still.
  const closeShipped = (at: string) =>
    void closeOut(id, "close", host).then((ok) => {
      if (ok && location.hash === at) leaveClosed(origin);
    });
  return (
    <>
      <div className="scrim" onClick={onClose} />
      <div className="menu" role="menu">
        <button
          role="menuitem"
          onClick={() => {
            onClose();
            onRename();
          }}
        >
          Rename
        </button>
        <button
          role="menuitem"
          onClick={() => {
            onClose();
            location.hash = sessionHash(id, host, true);
          }}
        >
          Review changes
        </button>
        <button
          role="menuitem"
          onClick={() => {
            onClose();
            void setWatch(id, !watched, host);
          }}
        >
          {watched ? "Stop watching" : "Watch"}
        </button>
        {canAdopt && (
          <button
            role="menuitem"
            onClick={() => {
              onClose();
              void adoptSession(id, host);
            }}
          >
            Add to the backlog
          </button>
        )}
        {shippable && (
          <button
            role="menuitem"
            onClick={() => {
              if (sure !== "ship") return setSure("ship");
              const at = location.hash;
              onClose();
              void shipHere(shippable, host, () => closeShipped(at));
            }}
          >
            {sure === "ship" ? [`Ship #${shippable.number}?`, ...shipWarnings(shippable, items, info ?? undefined), "Tap again"].join(" · ") : `Ship #${shippable.number}`}
          </button>
        )}
        <button
          role="menuitem"
          className="danger"
          onClick={() => {
            if (sure !== "close") return setSure("close");
            onClose();
            // With a close-out, its shipped items' clean worktrees go too (#362).
            const s = findSession(useApp.getState(), id, host);
            const tidies = (s && offered(s.status.state, s.work)) || shippedCheckout(items, boot, id);
            void (tidies ? closeOut(id, "close", host) : kill(id, host));
            leaveClosed(origin);
          }}
        >
          {sure === "close" ? `Close ${agent}? Tap again` : "Close"}
        </button>
      </div>
    </>
  );
}
