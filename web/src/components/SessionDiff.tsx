import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getJson, type Review } from "../lib/api";
import type { SessionId } from "../proto";
import { HOME, sessionHash } from "../lib/fleet";
import { useApp } from "../store";
import { Back } from "./icons";
import { Loading } from "./bits";
import { FileCard, firstOpen } from "./Review";

/** How often its diff is read again while the pane is open. */
const RELOAD_MS = 5000;

/**
 * A session's changes, read beside it (backlog #314): its repo's diff since the
 * last commit, untracked files included, as the Review page shows it, so you can
 * follow an agent's edits as they land without leaving the session. Beside the
 * chat or terminal on a desktop, over it on a phone. Replying about them stays
 * on the Review page, a link away.
 *
 * Keys, while it's open and you aren't typing: j and k pick a file, Enter opens
 * or closes it, Esc (or C) closes the pane.
 */
export function SessionDiff({
  session,
  host = HOME,
  turn,
  onClose,
  onDocs,
}: {
  session: SessionId;
  /** The session's machine (#494): another host's diff comes through home. */
  host?: string;
  /** The session's state: a new turn reads the diff again at once. */
  turn: string | undefined;
  onClose: () => void;
  /** D: the session's docs in this pane's place. */
  onDocs: () => void;
}) {
  const token = useApp((s) => s.token);
  const [review, setReview] = useState<Review | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Set<string>>(new Set());
  // Whether the first ones were opened for you: from then on it's yours, all closed too.
  const opened = useRef(false);
  const [picked, setPicked] = useState(0);
  const cards = useRef<(HTMLElement | null)[]>([]);

  const load = useCallback(async () => {
    if (!token) return;
    try {
      const r = await getJson<Review>(token, `/api/review/${session}`, host);
      setReview(r);
      setError(null);
      if (!opened.current && r.files.length > 0) {
        opened.current = true;
        setOpen(firstOpen(r.files));
      }
    } catch (e) {
      // A diff it had stays; with none, the pane says why.
      setError((e as Error).message);
    }
  }, [token, session, host]);

  useEffect(() => {
    setReview(null);
    setError(null);
    setOpen(new Set());
    opened.current = false;
    setPicked(0);
  }, [session, host]);
  useEffect(() => {
    void load();
    const every = setInterval(() => document.visibilityState === "visible" && void load(), RELOAD_MS);
    return () => clearInterval(every);
  }, [load, turn]);

  const files = useMemo(() => review?.files ?? [], [review]);
  // A reload with fewer keeps the pick on one.
  useEffect(() => setPicked((p) => Math.min(p, Math.max(0, files.length - 1))), [files.length]);
  const toggle = (path: string) =>
    setOpen((was) => {
      const next = new Set(was);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  const latest = useRef({ files, picked, toggle, onClose, onDocs });
  latest.current = { files, picked, toggle, onClose, onDocs };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const target = e.target instanceof Element ? e.target : null;
      if (target?.closest("textarea, input, select, [contenteditable]")) return;
      // A sheet over the page ('?') has the keys, Esc above all.
      if (document.querySelector("dialog[open]")) return;
      // Enter on a focused button or link is that control's.
      if (e.key === "Enter" && target?.closest("button, a, [role=button]")) return;
      const { files, picked, toggle, onClose, onDocs } = latest.current;
      const at = (n: number) => {
        const to = Math.max(0, Math.min(files.length - 1, n));
        setPicked(to);
        cards.current[to]?.scrollIntoView({ block: "nearest" });
      };
      let done = true;
      if (e.key === "Escape" || e.key === "C") onClose();
      else if (e.key === "D") onDocs();
      else if (e.key === "j") at(picked + 1);
      else if (e.key === "k") at(picked - 1);
      else if (e.key === "Enter" && files[picked]) toggle(files[picked].path);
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

  const added = files.reduce((n, f) => n + f.added, 0);
  const removed = files.reduce((n, f) => n + f.removed, 0);
  return (
    <aside className="session-docs session-diff" aria-label="Changes in this session">
      <header className="session-docs-head">
        <button className="icon-btn" aria-label="Close" onClick={onClose}>
          <Back />
        </button>
        <span className="session-docs-title">
          Changes
          {review && (
            <span className="session-diff-sum">
              {review.branch && <span className="branch">{review.branch}</span>}
              <span className="diff-add">+{added}</span>
              <span className="diff-del">−{removed}</span>
            </span>
          )}
        </span>
        <a className="link session-docs-full" href={sessionHash(session, host, true)}>
          Review
        </a>
      </header>
      <div className="session-docs-body session-diff-body">
        {error && review === null && (
          <p className="muted session-docs-empty">
            {error.includes("not a git") ? "This session's folder isn't a git repository." : `Couldn't read the diff: ${error}`}
          </p>
        )}
        {review === null && !error && <Loading rows={3} />}
        {review && files.length === 0 && <p className="muted session-docs-empty">No changes since the last commit.</p>}
        {files.map((f, i) => (
          <FileCard
            key={f.path}
            file={f}
            open={open.has(f.path)}
            picked={i === picked}
            onToggle={() => {
              setPicked(i);
              toggle(f.path);
            }}
            cardRef={(el) => {
              cards.current[i] = el;
            }}
          />
        ))}
        {review && review.omitted > 0 && (
          <p className="muted session-docs-empty">
            {review.omitted} more file{review.omitted === 1 ? "" : "s"} not shown; the change is too big for one look.
          </p>
        )}
      </div>
    </aside>
  );
}
