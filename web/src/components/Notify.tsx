import { useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import type { PushState } from "../lib/push";
import { when } from "../lib/jobs";
import type { PushRefusals } from "../proto";
import { install, sendTestPush, turnOffPush, turnOnPush, useApp, webServerConfig } from "../store";
import { Bell } from "./icons";

const HINT_KEY = "valk.pushHint";

/** What each state says, and whether it can be turned on from here. */
const TEXT: Record<Exclude<PushState, "unknown">, ReactNode> = {
  on: "You'll get one when an agent needs you, finishes or stops, while you're away: no typing at any session for a minute and a half, and this app not open.",
  off: "Get a notification when an agent needs you, finishes or stops while you're away.",
  denied: "Notifications are blocked for Valkyrie. Allow them in your browser's or phone's settings, then come back.",
  "install-first": "On iPhone and iPad, notifications need Valkyrie on your Home Screen: tap Share, then Add to Home Screen, and open it from there.",
  "needs-https": (
    <>
      Notifications need HTTPS. On the computer, run <code>tailscale serve --bg 8790</code> and open the
      https:// address.
    </>
  ),
  "desktop-app": "The desktop app notifies you itself when an agent needs you, finishes or stops.",
  unsupported: "This browser can't receive notifications.",
};

function TurnOn() {
  const busy = useApp((s) => s.pushBusy);
  return (
    <button className="primary" disabled={busy} onClick={() => void turnOnPush()}>
      {busy ? "Turning on…" : "Turn on"}
    </button>
  );
}

/** Settings' notifications section: whether they're on, and turning them on or off. */
export function NotifySettings() {
  const push = useApp((s) => s.push);
  const canInstall = useApp((s) => s.canInstall);
  const open = useApp((s) => s.status === "open");
  // Every device's, on any of them: the one that gets nothing can't tell (#622).
  const [refused, setRefused] = useState<PushRefusals[]>([]);
  const readRefused = useCallback(
    () =>
      webServerConfig().then(
        (s) => setRefused(s.push_refused ?? []),
        () => {}, // The web server's own section says why it can't be read.
      ),
    [],
  );
  useEffect(() => {
    if (open) void readRefused();
  }, [open, readRefused]);
  if (push === "unknown") return null;
  return (
    <section>
      <h2 className="section-title">
        Notifications <span className={`panel-state ${push}`}>{push === "on" ? "on" : "off"}</span>
      </h2>
      <div className="settings-card">
        <p className="panel-text">{TEXT[push]}</p>
        {refused.map((r, i) => (
          <p key={i} className="panel-text push-refused" role="status">
            <strong>
              {r.count} notifications to {r.device} were refused
            </strong>{" "}
            since {when(r.since_ms)}. The last, {when(r.last_ms)}: {r.why}
          </p>
        ))}
        <div className="panel-actions">
          {push === "off" && <TurnOn />}
          {push === "on" && (
            <>
              <button className="primary" onClick={() => void sendTestPush().then(readRefused)}>
                Send a test
              </button>
              <button className="ghost" onClick={() => void turnOffPush()}>
                Turn off
              </button>
            </>
          )}
          {canInstall && (
            <button className="ghost" onClick={() => void install()}>
              Install app
            </button>
          )}
        </div>
      </div>
    </section>
  );
}

/** Once, at the top of the inbox: notifications are the point of the phone app. */
export function NotifyHint() {
  const push = useApp((s) => s.push);
  const [dismissed, setDismissed] = useState(() => {
    try {
      return localStorage.getItem(HINT_KEY) === "no";
    } catch {
      return false;
    }
  });
  if (dismissed || (push !== "off" && push !== "install-first")) return null;
  const dismiss = () => {
    try {
      localStorage.setItem(HINT_KEY, "no");
    } catch {
      /* shown again next time */
    }
    setDismissed(true);
  };
  return (
    <div className="hint">
      <div className="hint-icon">
        <Bell />
      </div>
      <div className="hint-body">
        <div className="hint-title">Hear from your agents</div>
        <div className="hint-text">{push === "off" ? "A notification when one needs you while you're away." : TEXT["install-first"]}</div>
        <div className="hint-actions">
          {push === "off" && (
            <TurnOn />
          )}
          <button className="ghost" onClick={dismiss}>
            Not now
          </button>
        </div>
      </div>
    </div>
  );
}
