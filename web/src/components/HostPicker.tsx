// The host picker on the per-host screens (ADR-0026 §3, #492): backlog, docs,
// decisions, jobs and the daemon's own settings show one host at a time, home
// until another is picked. One pick serves all five. Nothing shows until this
// browser is paired with another host.

import type { ReactNode } from "react";
import { pickHost, useApp } from "../store";
import { ALL, HOME, hostChoices, reach, type Reach } from "../lib/fleet";
import { useFleet } from "./Connections";
import { EmptyState } from "./states";

/** The host the per-host screens show. */
export const usePicked = () => useApp((s) => s.picked);

/** Whether `host` can be asked now: home whenever the page runs, a far one once connected. */
export function useHostReach(host: string): Reach {
  return useApp((s) => {
    if (host === HOME) return "connected";
    const h = s.hosts[host];
    return h ? reach(h.status, h.paired) : "unreachable";
  });
}

const label = (host: string) => (host === HOME ? "home" : host === ALL ? "all hosts" : host);

/**
 * A chip naming the picked host, over a plain select (keyboard and phone pick
 * as they do any select). Hosts that aren't connected are listed with why, and
 * can't be picked, unless one is already: it stays, so the page can say so.
 * The shared pick by default; Jobs passes its own, with "all hosts" (#521),
 * and the new-job form one that chooses where the job goes.
 */
export function HostPicker({
  value,
  onPick = pickHost,
  all = false,
  title = "Which machine this screen shows",
}: { value?: string; onPick?: (host: string) => void; all?: boolean; title?: string } = {}) {
  const fleet = useFleet();
  const shared = usePicked();
  const picked = value ?? shared;
  const hosts = useApp((s) => s.hosts);
  if (!fleet) return null;
  return (
    <label className="host-pick" title={title}>
      <span className="host-pick-text">on {label(picked)} ▾</span>
      <select aria-label="Host" value={picked} onChange={(e) => onPick(e.target.value)}>
        {hostChoices(hosts, picked, all).map((c) => (
          <option key={c.host} value={c.host} disabled={c.disabled}>
            {c.label}
          </option>
        ))}
      </select>
    </label>
  );
}

/**
 * The page for `host`, or, while it isn't connected, a line saying so with a
 * way back to home. Never home's data in its place: an edit would land on the
 * wrong machine.
 */
export function HostGate({
  host,
  children,
  onHome = () => pickHost(HOME),
  homeLabel = "Show home",
}: {
  host: string;
  children: ReactNode;
  /** The way back; Jobs goes back to all hosts (#521). */
  onHome?: () => void;
  homeLabel?: string;
}) {
  const r = useHostReach(host);
  if (r === "connected") return <>{children}</>;
  const why: Record<Exclude<Reach, "connected">, string> = {
    connecting: "Connecting…",
    unreachable: `The home server can't reach ${host} on the tailnet right now.`,
    unpaired: `This browser isn't paired with ${host}: pair it in Settings › Connections.`,
    outdated: `${host} speaks another protocol: upgrade one of them.`,
  };
  return (
    <EmptyState
      title={r === "connecting" ? `Connecting to ${host}` : `${host} isn't connected`}
      hint={why[r]}
      action={{ label: homeLabel, run: onHome }}
    />
  );
}
