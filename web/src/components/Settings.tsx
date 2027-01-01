import { useEffect, useState } from "react";
import { lookList, lookText, setLook, useLook, useLooksVersion } from "../lib/theme";
import { proposalPopups, setProposalPopups } from "../lib/proposals";
import { openOn, setOpenOn, type OpenOn } from "../lib/openOn";
import { AddDeviceSettings } from "./AddDevice";
import { ChatSettingsSection } from "./Chats";
import { Back, Check } from "./icons";
import { NotifySettings } from "./Notify";
import { Backdrop } from "./Backdrop";
import { Connections, useHasHosts } from "./Connections";
import { HostGate, HostPicker, usePicked } from "./HostPicker";
import { HOME } from "../lib/fleet";
import { composing } from "../lib/keys";
import { SectionTabs, type Tab } from "./Nav";
import { HASH } from "../lib/routes";
import { usePageKeys } from "../lib/pageKeys";
import { followMain, pieceReviews, statusOn, useApp, webServerConfig } from "../store";
import type { FollowMainState, WebServerState } from "../proto";

const home = () => {
  location.hash = "#/";
};

/** Settings' tabs: this app and machine, and the other hosts. */
export const SETTINGS_TABS: Tab[] = [
  { label: "General", hash: HASH.settings },
  { label: "Connections", hash: HASH.connections },
];

/** The look, notifications and adding a device: what used to be three icons in
 * the inbox's bar. `connections`: the Connections tab instead, `pair` the host to
 * pair there. */
export function Settings({ connections = false, pair }: { connections?: boolean; pair?: string }) {
  const look = useLook();
  // A pack arriving adds to the list.
  useLooksVersion();

  // q or Esc goes back, when you aren't typing. Connections has its own keys.
  usePageKeys("settings", { q: home, Escape: home }, { off: connections });

  return (
    <div className="page">
      <Backdrop look={look} />
      <header className="topbar">
        <button className="icon-btn" aria-label="Back" onClick={home}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">Settings</h1>
        </div>
      </header>

      <SectionTabs tabs={SETTINGS_TABS} at={connections ? HASH.connections : HASH.settings} label="Settings" />
      {connections ? (
        <main className="inbox">
          <Connections pair={pair} />
        </main>
      ) : (
      <main className="inbox">
        <NotifySettings />
        <UpdateSettings />
        <AddDeviceSettings />
        <section>
          <h2 className="section-title">Look</h2>
          <div className="list" role="radiogroup" aria-label="Look">
            {lookList().map((l) => (
              <button key={l} className="row" role="radio" aria-checked={look === l} onClick={() => setLook(l)}>
                <span className="row-main">
                  <span className="row-name">{lookText(l).name}</span>
                  <span className="row-sub">{lookText(l).about}</span>
                </span>
                <span className="look-check">{look === l && <Check />}</span>
              </button>
            ))}
          </div>
        </section>
        <OpenOnSettings />
        <ChatSettingsSection />
        <ProposalSettings />
        <DaemonSettings />
      </main>
      )}
    </div>
  );
}

const OPEN_ON: { to: OpenOn; name: string; sub: string }[] = [
  { to: "inbox", name: "Home", sub: "What waits on you" },
  { to: "chat", name: "Chat", sub: "Your chats. The Home badge still counts" },
];

/** Which section the app opens on (#499): this browser's own, so a phone can
 * open on Chat while a desktop keeps the Inbox. */
function OpenOnSettings() {
  const [at, setAt] = useState(openOn);
  const pick = (to: OpenOn) => {
    setOpenOn(to);
    setAt(to);
  };
  return (
    <section>
      <h2 className="section-title">Open on</h2>
      <div className="list" role="radiogroup" aria-label="Open on">
        {OPEN_ON.map((o) => (
          <button key={o.to} className="row" role="radio" aria-checked={at === o.to} onClick={() => pick(o.to)}>
            <span className="row-main">
              <span className="row-name">{o.name}</span>
              <span className="row-sub">{o.sub}</span>
            </span>
            <span className="look-check">{at === o.to && <Check />}</span>
          </button>
        ))}
      </div>
    </section>
  );
}

/** Whether an agent's new backlog proposal pops up here (#194): this browser's own. */
function ProposalSettings() {
  const [on, setOn] = useState(proposalPopups);
  const flip = () => {
    setProposalPopups(!on);
    setOn(!on);
  };
  return (
    <section>
      <h2 className="section-title">Agent proposals</h2>
      <div className="list">
        <button className="row" role="switch" aria-checked={on} onClick={flip}>
          <span className="row-main">
            <span className="row-name">Pop up new ones</span>
            <span className="row-sub">
              When an agent files a backlog item, a toast lets you accept or decline it, or tap through to the
              backlog. This browser only.
            </span>
          </span>
          <span className="look-check">{on && <Check />}</span>
        </button>
      </div>
    </section>
  );
}

/** What each state of the daemon's web server reads as: a name and a line. */
function runText(s: WebServerState): { name: string; sub: string } {
  switch (s.run) {
    case "running":
      return { name: "Running", sub: `On http://${s.listen}` };
    case "starting":
      return { name: "Starting", sub: `On http://${s.listen}, in a few seconds` };
    case "off":
      return { name: "Off", sub: "Turn it on from valk's Settings to reach the app again" };
    case "service":
      return { name: "Stood aside", sub: "An old valk-web service runs it: valk setup web --remove" };
    case "taken":
      return { name: "Port taken", sub: `Something else listens on ${s.listen}: pick another port` };
    case "unmanaged":
      return { name: "Not kept here", sub: "This daemon doesn't start a web server" };
  }
}

/** The host part of a listen address and its port: `[::1]:9000` → `::1`, `9000`. */
function splitListen(listen: string): { host: string; port: string } {
  const at = listen.lastIndexOf(":");
  return { host: listen.slice(0, at).replace(/^\[|\]$/g, ""), port: listen.slice(at + 1) };
}

/** `host` with `port`, bracketed when it's IPv6. */
function joinListen(host: string, port: string): string {
  return host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
}

const LOCAL = "127.0.0.1";
const EVERY = "0.0.0.0";
/** How often the page asks what the server is doing while it's open. */
const POLL_MS = 2000;

/** The daemon's web server (#316, #321): on or off, where it listens, the
 * address phones open, and what it's doing. The daemon's settings, shared with
 * valk's settings panel. Turning it off, or opening it to every interface,
 * takes a second tap. */
/**
 * The daemon's own settings, on the picked host (#492): its web server and piece
 * reviews here, its updates near the top (#690), each under the picker. The rest of
 * the page is this browser's, or home's (the chat host is its setting, and
 * Connections lists home's `hosts`).
 */
function DaemonSettings() {
  const host = usePicked();
  const hasHosts = useHasHosts();
  return (
    <>
      {hasHosts && (
        <div className="settings-host">
          <h2 className="section-title">Daemon</h2>
          <HostPicker />
        </div>
      )}
      <HostGate host={host}>
        <WebServerSettings key={`web${host}`} host={host} />
        <PieceReviewSettings key={`reviews${host}`} host={host} />
      </HostGate>
    </>
  );
}

function WebServerSettings({ host: daemon }: { host: string }) {
  const [state, setState] = useState<WebServerState | null>(null);
  const [arming, setArming] = useState<"off" | "every" | "hosts" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [port, setPort] = useState("");
  const [url, setUrl] = useState("");
  // What the fields were filled from, so a poll doesn't overwrite your typing.
  const [shown, setShown] = useState<WebServerState | null>(null);
  // Asked once the connection is up: a page opened straight on Settings has none yet.
  const open = useApp((s) => statusOn(s, daemon) === "open");
  // On another host, this page reaches it through its web server's host
  // listener: turning either off drops it from here.
  const far = daemon !== HOME;
  const apply = (next: Promise<WebServerState>) =>
    next
      .then((now) => {
        setState(now);
        setError(null);
      })
      .catch((e: unknown) => setError(String(e instanceof Error ? e.message : e)));
  useEffect(() => {
    if (!open) return;
    void apply(webServerConfig({}, daemon));
    const timer = setInterval(() => void apply(webServerConfig({}, daemon)), POLL_MS);
    return () => clearInterval(timer);
  }, [open, daemon]);
  useEffect(() => {
    if (!state) return;
    if (shown && shown.listen === state.listen && shown.url === state.url) return;
    setPort(splitListen(state.listen).port);
    setUrl(state.url ?? "");
    setShown(state);
  }, [state, shown]);
  const change = (c: { on?: boolean; listen?: string; url?: string; host_listen?: boolean }) => {
    setArming(null);
    void apply(webServerConfig(c, daemon));
  };

  const on = state?.on ?? false;
  const host = state ? splitListen(state.listen).host : LOCAL;
  const custom = state !== null && host !== LOCAL && host !== EVERY;
  const tapOn = () => {
    if (!state) return;
    if (!on) return change({ on: true });
    if (arming !== "off") return setArming("off");
    change({ on: false });
  };
  const listenOn = (next: string) => {
    if (!state || next === host) return;
    if (next === EVERY && arming !== "every") return setArming("every");
    change({ listen: joinListen(next, splitListen(state.listen).port) });
  };
  const savePort = () => {
    if (!state || port.trim() === splitListen(state.listen).port) return;
    change({ listen: joinListen(host, port.trim()) });
  };
  const saveUrl = () => {
    if (!state || url.trim() === (state.url ?? "")) return;
    change({ url: url.trim() });
  };
  const enter = (save: () => void) => (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" && !composing(e)) {
      e.preventDefault();
      save();
    }
  };
  const run = state && runText(state);

  // A row's sub is one line: a prompt goes in its name.
  return (
    <section>
      <h2 className="section-title">Web server</h2>
      <div className="list">
        <button
          className="row"
          role="switch"
          aria-checked={on}
          disabled={!state}
          onClick={tapOn}
          onBlur={() => setArming(null)}
        >
          <span className="row-main">
            <span className="row-name">{arming === "off" ? "Tap again to turn it off" : "Start with Valkyrie"}</span>
            <span className="row-sub">
              {arming === "off"
                ? far
                  ? `${daemon} drops off here until it starts again`
                  : "This page stops too if the daemon serves it"
                : far
                  ? `Keeps the app running on ${daemon}`
                  : "Keeps this app running on this machine"}
            </span>
          </span>
          <span className="look-check">{on && <Check />}</span>
        </button>
        {run && (
          <div className="row web-run" data-run={state.run} role="status">
            <span className="row-main">
              <span className="row-name">{run.name}</span>
              <span className="row-sub">{error ?? run.sub}</span>
            </span>
          </div>
        )}
        {!run && error && (
          <div className="row" role="status">
            <span className="row-main">
              <span className="row-name">Couldn't read its settings</span>
              <span className="row-sub">{error}</span>
            </span>
          </div>
        )}
      </div>
      <h2 className="section-title">Listen on</h2>
      <div className="list" role="radiogroup" aria-label="Listen on">
        <button className="row" role="radio" aria-checked={host === LOCAL} disabled={!state} onClick={() => listenOn(LOCAL)}>
          <span className="row-main">
            <span className="row-name">This machine</span>
            <span className="row-sub">Recommended. Tailscale serve or a proxy here forwards to it</span>
          </span>
          <span className="look-check">{host === LOCAL && <Check />}</span>
        </button>
        <button
          className="row"
          role="radio"
          aria-checked={host === EVERY}
          disabled={!state}
          onClick={() => listenOn(EVERY)}
          onBlur={() => setArming(null)}
        >
          <span className="row-main">
            <span className="row-name">{arming === "every" ? "Tap again to listen on every interface" : "All interfaces"}</span>
            <span className="row-sub">
              {arming === "every"
                ? "Anyone who can reach the port can try to pair"
                : "For Docker or a proxy on another host, at your own risk"}
            </span>
          </span>
          <span className="look-check">{host === EVERY && <Check />}</span>
        </button>
        {custom && (
          <div className="row" role="radio" aria-checked="true" aria-disabled="true">
            <span className="row-main">
              <span className="row-name">{host}</span>
              <span className="row-sub">Set in settings.toml; pick one above to change it</span>
            </span>
            <span className="look-check">
              <Check />
            </span>
          </div>
        )}
      </div>
      <div className="web-fields">
        <label className="field">
          <span className="field-label">Port</span>
          <input
            inputMode="numeric"
            value={port}
            disabled={!state}
            onChange={(e) => setPort(e.target.value.replace(/\D/g, "").slice(0, 5))}
            onBlur={savePort}
            onKeyDown={enter(savePort)}
          />
        </label>
        <label className="field">
          <span className="field-label">Phone URL</span>
          <input
            type="url"
            inputMode="url"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            placeholder={state?.default_url ?? ""}
            value={url}
            disabled={!state}
            onChange={(e) => setUrl(e.target.value)}
            onBlur={saveUrl}
            onKeyDown={enter(saveUrl)}
          />
        </label>
      </div>
      <h2 className="section-title">Other machines</h2>
      <div className="list">
        <button
          className="row"
          role="switch"
          aria-checked={state?.host.on ?? false}
          disabled={!state}
          onClick={() => {
            if (!state) return;
            if (far && state.host.on && arming !== "hosts") return setArming("hosts");
            change({ host_listen: !state.host.on });
          }}
          onBlur={() => setArming(null)}
        >
          <span className="row-main">
            <span className="row-name">{arming === "hosts" ? "Tap again to turn it off" : "Let my other machines connect"}</span>
            <span className="row-sub">{arming === "hosts" ? `${daemon} drops off here: this page reaches it that way` : state ? hostText(state) : ""}</span>
          </span>
          <span className="look-check">{state?.host.on && <Check />}</span>
        </button>
      </div>
    </section>
  );
}

/** The host listener's line: where your other machines reach this
 * one, or why they can't. */
function hostText(s: WebServerState): string {
  const h = s.host;
  // The reason first: a `--web` daemon's is off with port 0, and says why (#568).
  if (h.note) return `Not listening: ${h.note}`;
  if (!h.on) return `Your tailnet machines reach port ${h.port}, each paired with a code`;
  return `On ${h.addrs.join(", ")}, your own machines only`;
}

/** Updates, on the picked host. */
function UpdateSettings() {
  const host = usePicked();
  return <FollowMainSettings key={host} host={host} />;
}

/** Whether the daemon keeps this install up to date (backlog #377, #473): the
 * daemon's setting, so it holds for every device. Stable follows releases, edge
 * the edge release, a source build main. */
function FollowMainSettings({ host }: { host: string }) {
  const [state, setState] = useState<FollowMainState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const hasHosts = useHasHosts();
  const open = useApp((s) => statusOn(s, host) === "open");
  // A machine that dropped can't be asked: Daemon, below, says why.
  const gone = host !== HOME && !open;
  const apply = (next: Promise<FollowMainState>) =>
    next
      .then((now) => {
        setState(now);
        setError(null);
      })
      .catch((e: unknown) => setError(String(e instanceof Error ? e.message : e)));
  useEffect(() => {
    if (!open) return;
    void apply(followMain(undefined, host));
    const timer = setInterval(() => void apply(followMain(undefined, host)), POLL_MS);
    return () => clearInterval(timer);
  }, [open, host]);

  const on = state?.on ?? false;
  const can = state?.install != null;
  const sub = gone
    ? `${host} isn't connected`
    : state?.install === "stable"
      ? "Downloads each release, switches once agents rest"
      : state?.install === "edge"
        ? "Downloads edge, switches once agents rest"
        : state?.install === "source"
          ? "Pulls and builds main, switches once agents rest"
          : state
            ? "Not on Windows, or on a daemon started for a test"
            : "";
  return (
    <section>
      {hasHosts ? (
        <div className="settings-host">
          <h2 className="section-title">Updates</h2>
          <HostPicker />
        </div>
      ) : (
        <h2 className="section-title">Updates</h2>
      )}
      <div className="list">
        <button
          className="row"
          role="switch"
          aria-checked={on}
          disabled={gone || !state || (!can && !on)}
          onClick={() => void apply(followMain(!on, host))}
        >
          <span className="row-main">
            <span className="row-name">Automatically update</span>
            <span className="row-sub">{sub}</span>
          </span>
          <span className="look-check">{on && <Check />}</span>
        </button>
        {!gone && (error ?? (on && state?.status)) && (
          <div className="row" role="status">
            <span className="row-main">
              <span className="row-name">{error ? (state ? "Couldn't change it" : "Couldn't read it") : state?.status}</span>
              {error && <span className="row-sub">{error}</span>}
            </span>
          </div>
        )}
      </div>
    </section>
  );
}

/** Whether a second agent reviews each piece's pull request before you're asked to
 * merge it (#571): the daemon's setting, off unless turned on, since it costs quota. */
function PieceReviewSettings({ host }: { host: string }) {
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const open = useApp((s) => statusOn(s, host) === "open");
  const apply = (next: Promise<boolean>) =>
    next
      .then((now) => {
        setOn(now);
        setError(null);
      })
      .catch((e: unknown) => setError(String(e instanceof Error ? e.message : e)));
  useEffect(() => {
    if (open) void apply(pieceReviews(undefined, host));
  }, [open, host]);
  return (
    <section>
      <h2 className="section-title">Features</h2>
      <div className="list">
        <button className="row" role="switch" aria-checked={on ?? false} disabled={on === null} onClick={() => void apply(pieceReviews(!on, host))}>
          <span className="row-main">
            <span className="row-name">Review each piece's pull request</span>
            <span className="row-sub">Uses more quota: a second agent checks it</span>
          </span>
          <span className="look-check">{on && <Check />}</span>
        </button>
        {error && (
          <div className="row" role="status">
            <span className="row-main">
              <span className="row-name">{on === null ? "Couldn't read it" : "Couldn't change it"}</span>
              <span className="row-sub">{error}</span>
            </span>
          </div>
        )}
      </div>
    </section>
  );
}
