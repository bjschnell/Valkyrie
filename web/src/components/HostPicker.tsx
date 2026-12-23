// The host picker on the per-host screens (ADR-0026 §3, #492): backlog, docs,
// decisions, jobs and the daemon's own settings show one host at a time, home
// until another is picked. One pick serves all five. Nothing shows until home
// lists another host; one this browser isn't paired with leads to pairing (#554).

import type { ReactNode } from "react";
import { pickHost, useApp } from "../store";
import { ALL, HOME, hostChoices, reach, UNPAIRED, type Reach } from "../lib/fleet";
import { pairHash } from "../lib/routes";
import { useHasHosts } from "./Connections";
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
 * and the new-job form one that chooses where the job goes. Picking a host this
 * browser isn't paired with opens its pairing (#554); with `pair` off (a form,
 * whose draft that would lose) it can't be picked.
 */
export function HostPicker({
  value,
  onPick = pickHost,
  all = false,
  pair = true,
  title = "Which machine this screen shows",
}: { value?: string; onPick?: (host: string) => void; all?: boolean; pair?: boolean; title?: string } = {}) {
  const hasHosts = useHasHosts();
  const shared = usePicked();
  const picked = value ?? shared;
  const hosts = useApp((s) => s.hosts);
  if (!hasHosts) return null;
  const choices = hostChoices(hosts, picked, all);
  const pick = (host: string) => {
    if (choices.find((c) => c.host === host)?.pair) location.hash = pairHash(host);
    else onPick(host);
  };
  return (
    <label className="host-pick" title={title}>
      <span className="host-pick-text">on {label(picked)} ▾</span>
      <select aria-label="Host" value={picked} onChange={(e) => pick(e.target.value)}>
        {choices.map((c) => (
          <option key={c.host} value={c.host} disabled={c.disabled || (c.pair && !pair && c.host !== picked)}>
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
  const why: Record<Exclude<Reach, "connected">, ReactNode> = {
    connecting: "Connecting…",
    unreachable: `The home server can't reach ${host} on the tailnet right now.`,
    unpaired: (
      <>
        It's {UNPAIRED}. <a href={pairHash(host)}>Pair</a>
      </>
    ),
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
