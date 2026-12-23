// Settings' Connections tab (ADR-0026 §3): the user's other machines, each with
// its own connection through the home server. A host that's outdated or
// unreachable is a row that says so; home and the other hosts carry on.

import { useEffect, useMemo, useRef, useState } from "react";
import { addHost, removeHost, retryHost, turnOnPushes, useApp, type FarHost } from "../store";
import { HOME, outdatedLine, reach, seenLine, UNPAIRED, unpairedHosts, validEntry, type Reach } from "../lib/fleet";
import { parseCode } from "../lib/pair";
import { deviceName } from "../lib/device";
import { usePageKeys } from "../lib/pageKeys";
import { HASH, pairHash } from "../lib/routes";
import { StateIcon } from "./bits";
import type { CSSProperties } from "react";

/** Color is state: the dot borrows the session states' colors. */
const DOT: Record<Reach, string> = {
  connected: "var(--done)",
  connecting: "var(--working)",
  unreachable: "var(--blocked)",
  unpaired: "var(--needs)",
  outdated: "var(--blocked)",
};

function ReachTag({ r }: { r: Reach }) {
  return (
    <span className="state-tag" style={{ "--state": DOT[r] } as CSSProperties}>
      {r}
    </span>
  );
}

/** Whether this browser holds any other host: then every session carries its host. */
export const useFleet = () => useApp((s) => Object.values(s.hosts).some((h) => h.paired));

/** Whether home lists any other host, paired with this browser or not (#554). */
export const useHasHosts = () => useApp((s) => Object.keys(s.hosts).length > 0);

/** The hosts this browser isn't paired with, for a merged list's rows (#554). */
export function useUnpaired(): string[] {
  const hosts = useApp((s) => s.hosts);
  return useMemo(() => unpairedHosts(hosts), [hosts]);
}

/** Opens Connections with `host` filled in, waiting for its code. */
export const openPairing = (host: string) => void (location.hash = pairHash(host));

/** A host whose rows are missing from a merged list because this browser isn't
 * paired with it (#554): it says so, and opens its pairing. */
export function PairRow({ host, picked }: { host: string; picked: boolean }) {
  return (
    <div className={`row-slot ${picked ? "picked" : ""}`} data-pick>
      <button className={`row pair-row ${picked ? "picked" : ""}`} onClick={() => openPairing(host)}>
        <StateIcon state="idle" />
        <span className="row-main">
          <span className="row-name">
            {host}: {UNPAIRED}
          </span>
        </span>
        <span className="pair-go">Pair</span>
      </button>
    </div>
  );
}

/** A session's host, as a word (rule 4): `home`, or the machine's name. Drawn
 * only once there's another host to tell it from. */
export function HostTag({ host }: { host: string }) {
  const fleet = useFleet();
  if (!fleet) return null;
  return <span className="tag host-tag">{host === HOME ? "home" : host}</span>;
}

/** What a row says about pushes (#456): only once the server says which hosts
 * it relays, and only for a host this browser is paired with. */
function pushLine(h: FarHost, watching: string[] | null, name: string): string | null {
  if (watching === null || !h.paired) return null;
  return watching.includes(name) ? "Pushes to this phone through home" : "No pushes from it yet";
}

/** What a row says under its name: why it isn't connected, or its version. */
function detail(name: string, h: FarHost, r: Reach): string {
  switch (r) {
    case "outdated":
      return outdatedLine(name, h.mismatch);
    case "unpaired":
      return h.paired ? `${name} refused this browser's token: pair again with a new code` : "Not paired from this browser yet";
    case "unreachable":
      return `The home server can't reach ${name} on the tailnet`;
    case "connecting":
      return "Connecting…";
    case "connected":
      return "Its sessions show in the Inbox";
  }
}

/** `pair`: a host to pair, its name filled in below (#554). */
export function Connections({ pair }: { pair?: string }) {
  const hosts = useApp((s) => s.hosts);
  const listed = useApp((s) => s.hostList);
  const now = useApp((s) => s.now);
  const version = useApp((s) => s.version);
  const watching = useApp((s) => s.watching);
  const [pushError, setPushError] = useState<{ name: string; why: string } | null>(null);
  const [turning, setTurning] = useState<string | null>(null);
  const names = Object.keys(hosts);
  const [sel, setSel] = useState(-1);
  const [opened, setOpened] = useState<string | null>(null);
  const [pairing, setPairing] = useState<string | null>(null);
  const add = useRef<HTMLInputElement>(null);
  // Waits for the host list on a fresh load; one paired meanwhile needs nothing.
  const wanted = pair !== undefined && unpairedHosts(hosts).includes(pair) ? hosts[pair].entry : null;
  useEffect(() => {
    if (wanted) setPairing(wanted);
  }, [wanted]);

  const pick = (i: number) => {
    const next = Math.max(0, Math.min(names.length - 1, i));
    setSel(next);
    document.querySelectorAll<HTMLElement>("[data-pick]")[next]?.scrollIntoView({ block: "nearest" });
  };
  const back = () => (location.hash = HASH.settings);
  usePageKeys("connections", {
    j: () => pick(sel + 1),
    k: () => pick(sel - 1),
    Enter: () => {
      const name = names[sel];
      if (name) setOpened(opened === name ? null : name);
    },
    a: () => add.current?.focus(),
    q: back,
    Escape: () => (opened ? setOpened(null) : sel >= 0 ? setSel(-1) : back()),
  });

  return (
    <>
      <section>
        <h2 className="section-title">This machine</h2>
        <div className="list">
          <div className="row">
            <span className="row-main">
              <span className="row-name">home</span>
              <span className="row-sub">The Valkyrie this page comes from{version ? ` · ${version}` : ""}</span>
            </span>
            <ReachTag r="connected" />
          </div>
        </div>
      </section>
      <section>
        <h2 className="section-title">Other hosts</h2>
        {listed === null ? (
          <p className="panel-text">Asking the home daemon for its hosts…</p>
        ) : names.length === 0 ? (
          <p className="panel-text">
            None yet. Add a machine on your tailnet that runs Valkyrie with its host listener on, by its name and a
            code from its own Settings.
          </p>
        ) : (
          <div className="list" role="list">
            {names.map((name, i) => {
              const h = hosts[name];
              const r = reach(h.status, h.paired);
              const open = opened === name;
              const pushes = pushLine(h, watching, name);
              const canWatch = watching !== null && h.paired && r === "connected" && !watching.includes(name);
              const watch = async () => {
                setTurning(name);
                setPushError(null);
                try {
                  await turnOnPushes(name);
                } catch (e) {
                  setPushError({ name, why: (e as Error).message });
                } finally {
                  setTurning(null);
                }
              };
              return (
                <div key={name} className="host-row" role="listitem">
                  <button
                    className="row"
                    data-pick
                    aria-current={sel === i || undefined}
                    aria-expanded={open}
                    onClick={() => {
                      setSel(i);
                      setOpened(open ? null : name);
                    }}
                  >
                    <span className="row-main">
                      <span className="row-name">
                        {name}
                        {h.entry !== name && <span className="tag"> {h.entry.slice(name.length + 1)}</span>}
                      </span>
                      <span className="row-sub">{detail(name, h, r)}</span>
                      {pushes && <span className="row-sub">{pushes}</span>}
                      <span className="row-sub">
                        <span className="tag">{h.version ?? "version unknown"}</span>{" "}
                        <span className="tag">seen {seenLine(h.seen, now)}</span>
                      </span>
                    </span>
                    <ReachTag r={r} />
                  </button>
                  {open && (
                    <div className="panel-actions host-actions">
                      {canWatch && (
                        <button className="ghost" disabled={turning === name} onClick={() => void watch()}>
                          {turning === name ? "Turning on…" : "Turn on pushes"}
                        </button>
                      )}
                      {r !== "connected" && r !== "unpaired" && (
                        <button className="ghost" onClick={() => retryHost(name)}>
                          Try again
                        </button>
                      )}
                      {r === "unpaired" && (
                        <button className="ghost" onClick={() => setPairing(h.entry)}>
                          Pair with a code
                        </button>
                      )}
                      <button className="ghost danger" onClick={() => void removeHost(name)}>
                        Remove
                      </button>
                    </div>
                  )}
                  {open && pushError?.name === name && <p className="panel-text pair-error">{pushError.why}</p>}
                </div>
              );
            })}
          </div>
        )}
      </section>
      <AddHost input={add} entry={pairing} onDone={() => setPairing(null)} />
    </>
  );
}

/** Add: a machine name and the code it showed (ADR-0026 §2). One primary button. */
function AddHost({
  input,
  entry,
  onDone,
}: {
  input: React.RefObject<HTMLInputElement | null>;
  /** A listed host to pair again: its name filled in. */
  entry: string | null;
  onDone: () => void;
}) {
  const [name, setName] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [lastEntry, setLastEntry] = useState<string | null>(null);
  if (entry !== lastEntry) {
    setLastEntry(entry);
    if (entry) setName(entry);
  }
  // The name is there: only the code is left to type.
  const codeBox = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (entry) codeBox.current?.focus();
  }, [entry]);
  const typed = parseCode(code);
  const ok = validEntry(name) && typed !== null && !busy;
  const submit = async () => {
    if (!ok || typed === null) return;
    setBusy(true);
    setError("");
    try {
      await addHost(name, typed, deviceName());
      setName("");
      setCode("");
      onDone();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section>
      <h2 className="section-title">Add a host</h2>
      <form
        className="settings-card"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <p className="panel-text">
          On the other machine, open Valkyrie's Settings, show a code under Add a device, and type it here with the
          machine's tailnet name.
        </p>
        <label className="field">
          <span className="field-label">Machine name</span>
          <input
            ref={input}
            value={name}
            placeholder="box, or laptop:7900"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        <label className="field">
          <span className="field-label">Code</span>
          <input
            ref={codeBox}
            value={code}
            placeholder="KQ7-4M2"
            autoCapitalize="characters"
            autoCorrect="off"
            spellCheck={false}
            onChange={(e) => setCode(e.target.value)}
          />
        </label>
        {error && <p className="panel-text pair-error">{error}</p>}
        <div className="panel-actions">
          <button className="primary" type="submit" disabled={!ok}>
            {busy ? "Adding…" : "Add"}
          </button>
        </div>
      </form>
    </section>
  );
}
