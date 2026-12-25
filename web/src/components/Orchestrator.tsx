import { useState } from "react";
import { openOrchestrator, useApp } from "../store";
import { Branches } from "./icons";

/** What it is, said wherever it's offered (#584). Bare "orchestrator" is always this
 * one; the agent driving one feature's pieces is a "feature orchestrator". */
export const ORCHESTRATOR_ABOUT = "One agent that oversees all your sessions";

function useOpen() {
  const [busy, setBusy] = useState(false);
  const open = async () => {
    if (busy) return;
    setBusy(true);
    await openOrchestrator();
    setBusy(false);
  };
  return { busy, open };
}

/** Whether one runs here; null until the daemon has said. */
export function useOrchestratorRuns(): boolean | null {
  return useApp((s) => (s.boot === 0 ? null : s.sessions.some((x) => x.supervisor && x.exited === null)));
}

/** The card that opens the orchestrator. Home has it only while none runs: running,
 * it's a row under Sessions like any other, and is drawn once. */
export function OrchestratorRow({ picked = false, keyed = false }: { picked?: boolean; keyed?: boolean }) {
  const runs = useOrchestratorRuns();
  const { busy, open } = useOpen();
  return (
    <div className={`row-slot new-row-slot orchestrator-slot ${picked ? "picked" : ""}`} data-pick>
      <button className={`row new-row ${picked ? "picked" : ""}`} disabled={busy} onClick={() => void open()}>
        <Branches />
        <span className="row-main">
          <span className="row-name">{busy ? "Opening…" : runs ? "Open the orchestrator" : "Start the orchestrator"}</span>
          <span className="row-sub">{ORCHESTRATOR_ABOUT}</span>
        </span>
        {keyed && <kbd className="new-row-key">O</kbd>}
      </button>
    </div>
  );
}

/** Opens the orchestrator, starting it if none runs. */
export function OrchestratorButton({ className = "ghost", label, disabled = false }: { className?: string; label: string; disabled?: boolean }) {
  const { busy, open } = useOpen();
  return (
    <button className={className} disabled={busy || disabled} title={ORCHESTRATOR_ABOUT} onClick={() => void open()}>
      {busy ? "Opening…" : label}
    </button>
  );
}
