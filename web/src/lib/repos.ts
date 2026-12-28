// The daemon's one list of repositories (backlog #240), as pickers show it.

import type { ContextProfile, RepoList } from "../proto";
import { base } from "./backlog";

export interface RepoChoice {
  repo: string;
  label: string;
}

/** The repositories to pick from, by name: the full path where two share one,
 * sorted by name. `keep` (the one already picked) stays offered even when the
 * list hasn't got it, so a select never loses its value. */
export function repoChoices(list: RepoList | null, keep?: string | null): RepoChoice[] {
  const paths = (list?.repos ?? []).map((r) => r.path);
  if (keep && !paths.includes(keep)) paths.push(keep);
  const named = paths.map((repo) => ({ repo, label: base(repo) }));
  const clash = (label: string) => named.filter((n) => n.label === label).length > 1;
  const out = named.map((n) => (clash(n.label) ? { ...n, label: n.repo } : n));
  out.sort((a, b) => a.label.localeCompare(b.label) || a.repo.localeCompare(b.repo));
  return out;
}

/** Whether `path` is one of the folders scanned. */
export const isScanned = (list: RepoList | null, path: string) =>
  list?.folders.some((f) => f.path === path) ?? false;

/** Whether `path` is offered already. */
export const isKnown = (list: RepoList | null, path: string) =>
  list?.repos.some((r) => r.path === path) ?? false;

/** Which repository adding `typed` gave: the daemon keeps a worktree's main
 * checkout, resolved, so it may not read as typed. The one added by hand that
 * wasn't before, else the one that reads as typed. */
export function addedRepo(before: RepoList | null, after: RepoList, typed: string): string | null {
  const was = new Set((before?.repos ?? []).filter((r) => r.added).map((r) => r.path));
  const fresh = after.repos.find((r) => r.added && !was.has(r.path));
  return (fresh ?? after.repos.find((r) => r.path === typed || r.label === typed))?.path ?? null;
}

/** The steering new sessions in `dir` get (backlog #453): the deepest folder
 * with a profile that holds it, else full. Without a worktree's main checkout;
 * `steeringFor` takes one. */
export function profileFor(list: RepoList | null, dir: string): ContextProfile {
  return steeringFor(list, dir).profile;
}

/** The steering new sessions in `dir` get, as the daemon decides it: the
 * deepest folder with a profile that holds `dir` or, for a worktree, its `main`
 * checkout; else full. One set on the worktree (rooted at `worktree`), or in it,
 * beats any from `main`, however deep that sits (backlog #515). `from` names that folder when only `main` reaches it, so
 * an inherited value reads as one (backlog #474). */
export function steeringFor(
  list: RepoList | null,
  dir: string,
  main?: string | null,
  worktree?: string | null,
): { profile: ContextProfile; from: string | null } {
  const holds = (path: string, folder: string) =>
    path === folder || path.startsWith(folder.endsWith("/") ? folder : `${folder}/`);
  const depth = (p: string) => p.split("/").filter(Boolean).length;
  const own = (folder: string) => (worktree != null && holds(dir, folder) && holds(folder, worktree) ? 1 : 0);
  // Ties go to the later path, as the daemon's sorted list and `max_by_key` do.
  const found = (list?.profiles ?? [])
    .filter((f) => holds(dir, f.path) || (main != null && holds(main, f.path)))
    .sort(
      (a, b) =>
        own(b.path) - own(a.path) ||
        depth(b.path) - depth(a.path) ||
        (a.path < b.path ? 1 : a.path > b.path ? -1 : 0),
    )[0];
  if (!found) return { profile: "full", from: null };
  return { profile: found.profile, from: holds(dir, found.path) ? null : found.label };
}

/** What each profile gives an agent, in a line. */
export const PROFILES: { id: ContextProfile; label: string; about: string }[] = [
  { id: "full", label: "Full", about: "Decisions, backlog and ship policies" },
  { id: "lean", label: "Lean", about: "A short start, nothing after" },
  { id: "none", label: "None", about: "The raw agent" },
];
