// `valk web`'s own HTTP API (not the daemon's): the device token as a bearer token.

import type { FileDiff } from "../proto";
import { HOME, tokenKey } from "./fleet";

export async function api(token: string, path: string, body?: unknown, host: string = HOME): Promise<Response> {
  const res = await fetch(hostPath(host, path), {
    method: body === undefined ? "GET" : "POST",
    headers: {
      Authorization: `Bearer ${token}`,
      ...farHeaders(host),
      ...(body === undefined ? {} : { "Content-Type": "application/json" }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return checked(res, host);
}

/** `path` on `host`: home's own, or through the home server to another host
 * (backlog #494), which only `/api/review`, `/api/step-image`, `/api/picture` and `/api/upload` go to. */
export function hostPath(host: string, path: string): string {
  return host === HOME ? path : `/hosts/${encodeURIComponent(host)}${path}`;
}

/** The far host's token for a request through the home server: from this
 * browser, in a header of its own (`Authorization` is home's). */
function farHeaders(host: string): Record<string, string> {
  if (host === HOME) return {};
  const far = localStorage.getItem(tokenKey(host));
  if (!far) throw new Error(`pair with ${host} first`);
  return { "X-Valk-Host-Token": far };
}

/** `res`, or why it failed; a far host's refused token says to pair with it. */
async function checked(res: Response, host: string): Promise<Response> {
  if (res.ok) return res;
  if (res.status === 401 && host !== HOME) throw new Error(`pair with ${host} again`);
  throw new Error((await res.text()) || `HTTP ${res.status}`);
}

export async function getJson<T>(token: string, path: string, host: string = HOME): Promise<T> {
  return (await api(token, path, undefined, host)).json() as Promise<T>;
}

/** What may be shown as a picture: nothing that can hold a script. */
const PICTURES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/** An image a step on item `item` kept (#733), as a `data:` URL: an `<img>` can't send
 * the token itself, and the page's policy takes images only from here or `data:`. */
export async function stepImage(token: string, item: number, name: string, host: string = HOME): Promise<string> {
  return dataUrl(await (await api(token, `/api/step-image/${item}/${encodeURIComponent(name)}`, undefined, host)).blob());
}

/** What an agent showed in a session (#744): a picture as a `data:` URL, or a page's
 * HTML, which the server sends as plain text and only a sandboxed frame may run. */
export async function shownFile(token: string, session: number, id: number, host: string = HOME): Promise<{ src: string } | { html: string }> {
  const blob = await (await api(token, `/api/picture/${session}/${id}`, undefined, host)).blob();
  return blob.type.startsWith("text/plain") ? { html: await blob.text() } : { src: await dataUrl(blob) };
}

async function dataUrl(blob: Blob): Promise<string> {
  if (!PICTURES.includes(blob.type)) throw new Error("not a picture");
  return new Promise((done, fail) => {
    const reader = new FileReader();
    reader.onload = () => done(reader.result as string);
    reader.onerror = () => fail(reader.error ?? new Error("can't read it"));
    reader.readAsDataURL(blob);
  });
}

/** Sends a file to `host`'s machine, where its agents can read it; its saved path. */
export async function upload(token: string, file: File, host: string = HOME): Promise<string> {
  const res = await fetch(hostPath(host, `/api/upload?name=${encodeURIComponent(file.name)}`), {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, ...farHeaders(host), "Content-Type": "application/octet-stream" },
    body: file,
  });
  return ((await (await checked(res, host)).json()) as { path: string }).path;
}

export interface Place {
  path: string;
  label: string;
  git: boolean;
  /** For a folder in a linked worktree, its main checkout (backlog #474). */
  main?: string;
  /** With `main`, that worktree's own root (backlog #515). */
  worktree?: string;
}

export interface Places {
  home: string;
  shell: string;
  recent: Place[];
}

export interface Listing {
  path: string;
  label: string;
  parent: string | null;
  git: boolean;
  main?: string;
  /** With `main`, that worktree's own root (backlog #515). */
  worktree?: string;
  dirs: Place[];
}

// One file of a diff: the wire's own type, since a review run's PR (#365) comes
// over the daemon connection too.
export type { Change, FileDiff } from "../proto";

export interface Review {
  root: string;
  branch: string | null;
  files: FileDiff[];
  omitted: number;
}
