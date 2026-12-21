// Move to a project (#497): a chat that turned into work starts a session in a
// repo. Pick the repo, read and edit the summary the chat's own agent wrote,
// take the whole chat along as a file or not, and start. The repo's own agent
// and steering apply, as chips you can change. The chat keeps running.
//
// Rule 2: "Start in <repo>" is the dialog's one primary. Rule 7: j/k pick a
// repo, Enter starts, Esc cancels (in the summary, Ctrl+Enter starts).

import { useEffect, useMemo, useRef, useState } from "react";
import type { ContextProfile, SessionInfo } from "../proto";
import { base } from "../lib/backlog";
import { lastRan, type Ran } from "../lib/compose";
import { sessionHash } from "../lib/fleet";
import { PROFILES, profileFor, repoChoices } from "../lib/repos";
import { draftMove, moveChat, toast, useApp } from "../store";
import { AgentChip, rememberedRan, rememberStart } from "./Composer";
import { useRepos } from "./Repos";
import { MAC } from "./Terminal";

export function MoveChatDialog({ chat, onClose }: { chat: SessionInfo; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const back = useRef<HTMLElement | null | undefined>(undefined);
  if (back.current === undefined) back.current = document.activeElement as HTMLElement | null;
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal();
    return () => back.current?.focus?.({ preventScroll: true });
  }, []);
  const downOn = useRef<EventTarget | null>(null);

  const items = useApp((s) => s.items);
  const sessions = useApp((s) => s.sessions);
  const { list } = useRepos();
  const repos = useMemo(() => repoChoices(list), [list]);
  const [sel, setSel] = useState(0);
  const repo = repos[sel]?.repo ?? null;

  // The summary the chat's own agent writes; yours once you edit it.
  const [summary, setSummary] = useState<string | null>(null);
  const [fallback, setFallback] = useState<string | null>(null);
  const [drafting, setDrafting] = useState(true);
  const [draftFailed, setDraftFailed] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    draftMove(chat.id)
      .then((d) => {
        if (gone) return;
        setSummary((s) => s ?? d.summary);
        setFallback(d.fallback);
      })
      .catch((e: unknown) => !gone && setDraftFailed(e instanceof Error ? e.message : String(e)))
      .finally(() => !gone && setDrafting(false));
    return () => {
      gone = true;
    };
  }, [chat.id]);

  const [transcript, setTranscript] = useState(true);
  const [pickedRan, setPickedRan] = useState<Ran | null>(null);
  const [pickedProfile, setPickedProfile] = useState<ContextProfile | null>(null);
  useEffect(() => {
    setPickedRan(null);
    setPickedProfile(null);
  }, [repo]);
  const ran = pickedRan ?? lastRan(repo, rememberedRan(), items, sessions);
  const profile = pickedProfile ?? (repo ? profileFor(list, repo) : "full");
  const [busy, setBusy] = useState(false);

  const text = summary ?? "";
  const canStart = !!repo && !busy && !drafting && text.trim() !== "";
  const start = async () => {
    if (!canStart || !repo) return;
    setBusy(true);
    try {
      const id = await moveChat(chat.id, {
        cwd: repo,
        agent: ran.agent,
        model: ran.model ?? "",
        // The folder's own unless you changed it.
        profile: pickedProfile,
        summary: text,
        transcript,
      });
      rememberStart(repo, ran);
      onClose();
      location.hash = sessionHash(id);
    } catch (e) {
      toast(`Couldn't move the chat: ${(e as Error).message}`);
      setBusy(false);
    }
  };

  const pick = (i: number) => {
    if (!repos.length) return;
    const next = Math.max(0, Math.min(repos.length - 1, i));
    setSel(next);
    dialog.current?.querySelectorAll<HTMLElement>(".move-repos [data-pick]")[next]?.scrollIntoView({ block: "nearest" });
  };
  const onKey = (e: React.KeyboardEvent) => {
    const typing = (e.target as HTMLElement).closest("textarea, input, select");
    if (typing) {
      if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        void start();
      }
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "j" || e.key === "ArrowDown") {
      e.preventDefault();
      pick(sel + 1);
    } else if (e.key === "k" || e.key === "ArrowUp") {
      e.preventDefault();
      pick(sel - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      void start();
    }
  };

  const name = repo ? base(repo) : "a repo";
  return (
    <dialog
      ref={dialog}
      className="keys move"
      aria-labelledby="move-title"
      onClose={onClose}
      onKeyDown={onKey}
      onPointerDown={(e) => (downOn.current = e.target)}
      onClick={(e) => e.target === dialog.current && downOn.current === dialog.current && onClose()}
    >
      <div className="keys-box">
        <h2 className="keys-title" id="move-title">
          Move to a project
        </h2>
        <div className="keys-body move-body">
          <h3 className="section-title">Repo</h3>
          {repos.length === 0 ? (
            <p className="muted">No repos yet: add one from New session.</p>
          ) : (
            <div className="list move-repos" role="listbox" aria-label="Repo">
              {repos.map((r, i) => (
                <div key={r.repo} className={`row-slot ${i === sel ? "picked" : ""}`} data-pick>
                  <button
                    role="option"
                    aria-selected={i === sel}
                    className={`row ${i === sel ? "picked" : ""}`}
                    onClick={() => setSel(i)}
                    onDoubleClick={() => void start()}
                  >
                    <span className="row-main">
                      <span className="row-name">{r.label}</span>
                      <span className="row-sub">{r.repo.replace(/^\/home\/[^/]+/, "~")}</span>
                    </span>
                  </button>
                </div>
              ))}
            </div>
          )}

          <label className="field">
            <span className="field-label">Summary it starts on</span>
            {drafting && summary === null ? (
              <div className="move-drafting" role="status">
                <span className="spin" /> {chat.status.agent} is writing the summary…
              </div>
            ) : (
              <textarea
                className="move-summary"
                rows={8}
                value={text}
                onChange={(e) => setSummary(e.target.value)}
                aria-describedby={fallback || draftFailed ? "move-why" : undefined}
              />
            )}
            {(fallback || draftFailed) && (
              <span className="field-about" id="move-why">
                {draftFailed
                  ? `No summary: ${draftFailed}. Write one here.`
                  : `The chat's own agent couldn't write one (${fallback}), so this is its last reply.`}
              </span>
            )}
          </label>

          <label className="check-row">
            <input type="checkbox" checked={transcript} onChange={(e) => setTranscript(e.target.checked)} />
            <span className="check-what">
              <span className="check-name">The whole chat as a file</span>
              <span className="check-about">Kept privately; the new session reads it when the summary leaves something out</span>
            </span>
          </label>

          <div className="composer-chips move-chips">
            <AgentChip ran={ran} onPick={setPickedRan} />
            <label className="composer-chip">
              <span className="sr-only">Steering</span>
              <select value={profile} onChange={(e) => setPickedProfile(e.target.value as ContextProfile)}>
                {PROFILES.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.label} steering
                  </option>
                ))}
              </select>
              <span aria-hidden="true">{PROFILES.find((p) => p.id === profile)?.label ?? profile} steering ▾</span>
            </label>
          </div>
        </div>
        <div className="keys-foot move-foot">
          <span className="muted">The chat keeps running. {MAC ? "⌘" : "Ctrl"}+Enter starts from the summary.</span>
          <button className="ghost" onClick={onClose}>
            Cancel
          </button>
          <button className="primary" disabled={!canStart} onClick={() => void start()}>
            {busy ? "Starting…" : `Start in ${name}`}
          </button>
        </div>
      </div>
    </dialog>
  );
}
