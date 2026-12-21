// The host picker on the per-host screens (ADR-0026 §3, #492): backlog, docs,
// decisions, jobs and the daemon's own settings show one host at a time, home
// until another is picked. One pick serves all five. Nothing shows until this
// browser is paired with another host.

import type { ReactNode } from "react";
import { pickHost, useApp } from "../store";
import { HOME, hostChoices, reach, type Reach } from "../lib/fleet";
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

const label = (host: string) => (host === HOME ? "home" : host);

/**
 * A chip naming the picked host, over a plain select (keyboard and phone pick
 * as they do any select). Hosts that aren't connected are listed with why, and
 * can't be picked, unless one is already: it stays, so the page can say so.
 */
export function HostPicker() {
  const fleet = useFleet();
  const picked = usePicked();
  const hosts = useApp((s) => s.hosts);
  if (!fleet) return null;
  return (
    <label className="host-pick" title="Which machine this screen shows">
      <span className="host-pick-text">on {label(picked)} ▾</span>
      <select aria-label="Host" value={picked} onChange={(e) => pickHost(e.target.value)}>
        {hostChoices(hosts, picked).map((c) => (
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
export function HostGate({ host, children }: { host: string; children: ReactNode }) {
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
      action={{ label: "Show home", run: () => pickHost(HOME) }}
    />
  );
}
