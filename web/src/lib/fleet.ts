// The user's other machines (ADR-0026 §3): one connection per host, through the
// home server's `/hosts/{name}/ws`. Home is `HOME`; every other host goes by its
// tailnet machine name (an entry of `hosts` in the home daemon's settings.toml,
// with an optional `:port`). What's here is pure: the store holds the sockets.

import type { Status } from "../net/conn";
import type { Mismatch } from "./protocol";
import { age } from "./time";

/** The home daemon's key. No machine name is empty, so it can't collide. */
export const HOME = "";
/** The Jobs screen's pick for every connected host at once (#521). No `hosts`
 * entry can be it: a machine name has no `*`. */
export const ALL = "*";

/** The close codes the home server's host proxy ends a pipe with (#486). */
export const CLOSE = {
  notListed: 4404,
  notYours: 4403,
  unreachable: 4502,
  farUnpaired: 4411,
} as const;

/** What a far pipe's close code means for its row; `null` for any other code,
 * which is a dropped connection like home's. `retry`: worth trying again. */
export function closeStatus(code: number): { status: Status; retry: boolean } | null {
  switch (code) {
    case CLOSE.unreachable:
      return { status: "unreachable", retry: true };
    case CLOSE.notListed:
    case CLOSE.notYours:
      return { status: "unreachable", retry: false };
    case CLOSE.farUnpaired:
      return { status: "unpaired", retry: false };
    default:
      return null;
  }
}

/** A host's row on the connections screen, as the ADR names its states. */
export type Reach = "connected" | "connecting" | "unreachable" | "unpaired" | "outdated";

/** A connection's status as a row's reachability. No token is unpaired. */
export function reach(status: Status | null, paired: boolean): Reach {
  if (!paired) return "unpaired";
  switch (status) {
    case "open":
    case "updated":
      return "connected";
    case "unpaired":
      return "unpaired";
    case "outdated":
      return "outdated";
    case "unreachable":
    case "offline":
      return "unreachable";
    default:
      return "connecting";
  }
}

/** What a merged list says of a host this browser holds no working token for (#554). */
export const UNPAIRED = "not paired on this device";

/** The hosts on home's list this browser isn't paired with, by name: tokens are
 * kept per browser, so what's on them is missing from every merged list here. */
export const unpairedHosts = (hosts: Record<string, { paired: boolean; status: Status | null }>): string[] =>
  Object.entries(hosts)
    .filter(([, h]) => reach(h.status, h.paired) === "unpaired")
    .map(([name]) => name);

/** A host's entry without its port: the name its sessions are tagged with. */
export const hostName = (entry: string) => entry.replace(/:\d+$/, "");

/** `#/s/12` at home, `#/s/12@box` on box. */
export function sessionHash(id: number, host: string = HOME, review = false): string {
  return `#/s/${id}${host === HOME ? "" : `@${host}`}${review ? "/review" : ""}`;
}

/** A session route's parts, or `null` when `hash` isn't one. */
export function parseSessionHash(hash: string): { id: number; host: string; review: boolean } | null {
  const m = /^#\/s\/(\d+)(?:@([a-z0-9-]{1,63}))?(\/review)?$/.exec(hash);
  if (!m) return null;
  return { id: Number(m[1]), host: m[2] ?? HOME, review: !!m[3] };
}

/** One key for a session on any host: its id at home, `id@host` elsewhere. */
export const sessionKey = (id: number, host: string = HOME) => (host === HOME ? `${id}` : `${id}@${host}`);

/** Where a far host's token is kept: in this browser only, never on a server. */
export const tokenKey = (name: string) => `valk.host.${name}`;
/** When each host last answered, by name: this browser's clock. */
export const SEEN_KEY = "valk.hosts.seen";

/** What a far host leaves out of the merged lists: anything but connected. */
export const merges = (r: Reach) => r === "connected";

/** `rows` of every host, home's first, each tagged with its host. Hosts that
 * aren't connected leave theirs out. */
export function merged<T>(home: T[], far: { name: string; reach: Reach; rows: T[] }[]): { row: T; host: string }[] {
  return [
    ...home.map((row) => ({ row, host: HOME })),
    ...far.filter((h) => merges(h.reach)).flatMap((h) => h.rows.map((row) => ({ row, host: h.name }))),
  ];
}

/** The line an outdated host's row says: a row, never a failure. */
export function outdatedLine(name: string, m: Mismatch | null): string {
  if (!m || m.app === null) return `${name} speaks another protocol: upgrade one of them`;
  return `${name} runs protocol ${m.daemon}, this app speaks ${m.app}: upgrade one of them`;
}

/** `5m ago`, `never`. */
export function seenLine(at: number | null, now: number): string {
  return at === null ? "never" : `${age(at, now)} ago`;
}

/** Whether `text` reads as a `hosts` entry: a machine name, an optional port. */
export function validEntry(text: string): boolean {
  const m = /^([a-z0-9-]{1,63})(?::(\d{1,5}))?$/.exec(text.trim().toLowerCase());
  return !!m && (m[2] === undefined || (Number(m[2]) > 0 && Number(m[2]) < 65536));
}

/** One choice in the per-host screens' picker (#492). */
export interface HostChoice {
  host: string;
  label: string;
  disabled: boolean;
  /** Not paired on this browser (#554): picking it opens its pairing instead. */
  pair?: true;
}

/**
 * The picker's choices: home first, then each host by name. One that isn't
 * connected says why and can't be picked, unless it's picked already: it stays,
 * so the screen can say it dropped. One this browser isn't paired with leads to
 * pairing it (#554). With `all`, "all hosts" leads.
 */
export function hostChoices(hosts: Record<string, { paired: boolean; status: Status | null }>, picked: string, all = false): HostChoice[] {
  const far = Object.entries(hosts)
    .map(([name, h]): HostChoice => {
      const r = reach(h.status, h.paired);
      if (r === "unpaired") return { host: name, label: `${name} (${UNPAIRED})`, disabled: false, pair: true };
      return { host: name, label: r === "connected" ? name : `${name} (${r})`, disabled: r !== "connected" && name !== picked };
    });
  const home = { host: HOME, label: "home", disabled: false };
  // Jobs (#521) lists every host at once first, and starts there.
  return all ? [{ host: ALL, label: "all hosts", disabled: false }, home, ...far] : [home, ...far];
}
