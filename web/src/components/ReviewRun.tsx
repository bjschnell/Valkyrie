import { useEffect, useMemo, useRef, useState } from "react";
import type { PrReview } from "../proto";
import { from, ordinal, prLabel, runQueue, runSummary } from "../lib/reviewRun";
import { composing } from "../lib/keys";
import { HASH } from "../lib/routes";
import { goBack, useOrigin } from "../lib/origin";
import { usePageKeys } from "../lib/pageKeys";
import { commentPr, mergePr, reviewPr, supervisorWatch, toast, useApp } from "../store";
import { Back } from "./icons";
import { Loading } from "./bits";
import { CheckProofs } from "./CheckProof";
import { FileCard, firstOpen } from "./Review";

/**
 * The review run (backlog #365, doc 15 G4), opened from an Inbox `merge PR`
 * row: the merge-ready PRs one at a time, in the merge order the PR poll worked
 * out. Each shows its CI state, its place in the order and what it collides
 * with, its session's wrap-up, the proof for its item's "Done when" lines (#736)
 * and its diff. Merge (as you, one PR per press),
 * Comment (its session hears it as its next prompt), Skip. After a merge the next
 * PR is read again, since the merge may have changed what it collides with.
 * Beside the Inbox on a desktop, the whole screen on a phone.
 *
 * Keys: m merges, c comments, → skips, o opens it on GitHub, j and k pick a
 * file, Enter opens or closes it, Esc leaves.
 */
export function ReviewRun({ first }: { first?: string }) {
  // Opened from a session (#762), it goes back there.
  const origin = useOrigin();
  const leave = () => {
    if (origin) goBack(origin);
    else location.hash = HASH.inbox;
  };
  const moves = useApp((s) => s.moves);
  // The queue as it was when the run began: a merge's push mustn't reshuffle it.
  const [queue, setQueue] = useState<string[] | null>(null);
  const [at, setAt] = useState(0);
  const [merged, setMerged] = useState(0);
  const [review, setReview] = useState<PrReview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [comment, setComment] = useState<string | null>(null);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [picked, setPicked] = useState(0);
  const cards = useRef<(HTMLElement | null)[]>([]);
  const box = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (queue !== null) return;
    let gone = false;
    supervisorWatch()
      .then((w) => w.prs)
      .catch(() => [])
      .then((prs) => !gone && setQueue(from(first, runQueue(moves, prs))));
    return () => {
      gone = true;
    };
  }, [queue, moves]);

  const url = queue?.[at] ?? null;
  useEffect(() => {
    setReview(null);
    setError(null);
    setComment(null);
    setPicked(0);
    setOpen(new Set());
    if (!url) return;
    let gone = false;
    reviewPr(url)
      .then((r) => {
        if (gone) return;
        setReview(r);
        setOpen(firstOpen(r.files));
      })
      .catch((e) => !gone && setError((e as Error).message));
    return () => {
      gone = true;
    };
  }, [url]);

  // Past the last one: say what the run did, and go back to the Inbox.
  useEffect(() => {
    if (queue !== null && url === null) {
      toast(runSummary(merged, Math.max(0, at)));
      leave();
    }
  }, [queue, url, merged, at]);

  const files = useMemo(() => review?.files ?? [], [review]);
  const toggle = (path: string) =>
    setOpen((was) => {
      const next = new Set(was);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  const pick = (n: number) => {
    const to = Math.max(0, Math.min(files.length - 1, n));
    setPicked(to);
    cards.current[to]?.scrollIntoView({ block: "nearest" });
  };

  const merge = async () => {
    if (!url || !review || busy) return;
    setBusy(`Merging ${prLabel(url)}…`);
    try {
      const said = await mergePr(url);
      toast(said.charAt(0).toUpperCase() + said.slice(1));
      setMerged((n) => n + 1);
      // Out of the queue: the next one takes its place and is read again.
      setQueue((q) => (q ? q.filter((u) => u !== url) : q));
    } catch (e) {
      toast((e as Error).message);
    } finally {
      setBusy(null);
    }
  };
  const skip = () => !busy && setAt((n) => n + 1);
  const startComment = () => {
    if (busy) return;
    setComment((c) => c ?? "");
    setTimeout(() => box.current?.focus(), 0);
  };
  const send = async () => {
    const text = comment?.trim();
    if (!url || !text) return;
    try {
      const said = await commentPr(url, text);
      toast(`Comment ${said}`);
      setComment(null);
    } catch (e) {
      toast(`Can't send it: ${(e as Error).message}`);
    }
  };

  usePageKeys(
    "run",
    {
      m: () => void merge(),
      c: startComment,
      ArrowRight: skip,
      o: () => url && window.open(url, "_blank", "noopener"),
      j: () => pick(picked + 1),
      k: () => pick(picked - 1),
      Enter: () => files[picked] && toggle(files[picked].path),
      Escape: leave,
    },
    { blurOnEscape: true },
  );

  const w = review?.watched;
  const added = files.reduce((n, f) => n + f.added, 0);
  const removed = files.reduce((n, f) => n + f.removed, 0);
  return (
    <section className="review-run" aria-label="Review run">
      <header className="review-run-head">
        <button className="icon-btn" aria-label={`Back to ${origin?.label ?? "Home"}`} onClick={leave}>
          <Back />
        </button>
        <span className="review-run-title">
          Review run
          {queue && queue.length > 0 && (
            <span className="muted">
              {" "}
              {Math.min(at + 1, queue.length)} of {queue.length}
            </span>
          )}
        </span>
      </header>
      {queue === null || (url && !review && !error) ? (
        <Loading rows={4} />
      ) : !url ? null : (
        <div className="review-run-body">
          <div className="review-run-pr">
            <a className="review-run-name" href={url} target="_blank" rel="noopener">
              {prLabel(url)}
              {review?.title && <span className="review-run-pr-title"> {review.title}</span>}
            </a>
            {error && <p className="review-run-warn">Couldn't read it: {error}</p>}
            {w && (
              <p className="review-run-state">
                <span className={`supervisor-state state-${w.state}`}>{w.state}</span>
                {w.detail && w.detail !== w.state && <span className="muted"> · {w.detail}</span>}
                {w.order != null && <span className="muted"> · {ordinal(w.order)} to merge</span>}
              </p>
            )}
            {w && <p className={w.merge_note ? "review-run-warn" : "muted"}>{w.merge_note ?? "Collides with no other open PR"}</p>}
            {review?.handoff?.done && (
              <p>
                <span className="muted">Done </span>
                {review.handoff.done}
              </p>
            )}
            {review?.handoff?.left && review.handoff.left.length > 0 && (
              <p>
                <span className="muted">Left </span>
                {review.handoff.left.join(", ")}
              </p>
            )}
            {review && review.session == null && <p className="muted">Its session has ended: a comment resumes it.</p>}
            {review?.diff_error && <p className="review-run-warn">{review.diff_error}</p>}
            {review?.proof && <CheckProofs proof={review.proof} />}
            <div className="review-run-acts">
              <button className="primary" disabled={!review || !!busy} onClick={() => void merge()}>
                {busy ?? "Merge"}
              </button>
              <button className="ghost" disabled={!!busy} onClick={startComment}>
                Comment
              </button>
              <button className="ghost" disabled={!!busy} onClick={skip}>
                Skip
              </button>
            </div>
            {comment !== null && (
              <div className="review-run-comment">
                <textarea
                  ref={box}
                  rows={3}
                  value={comment}
                  placeholder="Its session hears this as its next prompt"
                  onChange={(e) => setComment(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.shiftKey && !composing(e)) {
                      e.preventDefault();
                      void send();
                    } else if (e.key === "Escape" && !composing(e)) {
                      e.preventDefault();
                      setComment(null);
                    }
                  }}
                />
                <button className="ghost" disabled={!comment.trim()} onClick={() => void send()}>
                  Send
                </button>
              </div>
            )}
          </div>
          {review && (
            <div className="review-run-diff">
              <p className="session-diff-sum">
                {files.length} {files.length === 1 ? "file" : "files"}
                <span className="diff-add"> +{added}</span>
                <span className="diff-del"> −{removed}</span>
                {review.omitted > 0 && <span className="muted"> · {review.omitted} too big to show</span>}
              </p>
              {files.map((f, i) => (
                <FileCard
                  key={f.path}
                  file={f}
                  open={open.has(f.path)}
                  picked={i === picked}
                  onToggle={() => toggle(f.path)}
                  cardRef={(el) => {
                    cards.current[i] = el;
                  }}
                />
              ))}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
