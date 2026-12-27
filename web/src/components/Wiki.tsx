import { useEffect, useRef, useState } from "react";
import { MemoryTabs } from "./Nav";
import type { WikiListing, WikiPage } from "../proto";
import { toast, wikiExplore, wikiListing, wikiPage } from "../store";
import { useCached } from "../cache";
import { exploreLabel, staleCount, wikiSummary } from "../lib/wiki";
import { repoChoices } from "../lib/repos";
import { RepoSelect, useRepos } from "./Repos";
import { Loading } from "./bits";
import { EmptyState, ErrorState } from "./states";
import { Back } from "./icons";
import { Markdown } from "./Markdown";
import { usePageKeys } from "../lib/pageKeys";
import { sessionHash } from "../lib/fleet";
import { atHost } from "../lib/routes";
import { HostGate, HostPicker, usePicked } from "./HostPicker";

const REPO_KEY = "valk.wiki.repo";

function readRepo(): string | null {
  try {
    return localStorage.getItem(REPO_KEY);
  } catch {
    return null;
  }
}

function keepRepo(repo: string) {
  try {
    localStorage.setItem(REPO_KEY, repo);
  } catch {
    // A private window: the pick lasts the visit.
  }
}

const home = () => {
  location.hash = "#/";
};

/**
 * The repository wiki (backlog #210): pages agents wrote about how a
 * repository is built, stale ones marked. From here you start the agent that
 * maps the repository, or one that rewrites only the stale pages; either asks a
 * second tap first, since it starts an agent, then opens its session.
 */
export function WikiView() {
  // The picked host's repositories and wikis (#508), as Memory's other tabs.
  const host = usePicked();
  const { list } = useRepos(host);
  const choices = repoChoices(list);
  const [picked, setPicked] = useState<string | null>(readRepo);
  const repo = picked !== null && choices.some((c) => c.repo === picked) ? picked : (choices[0]?.repo ?? null);
  const [reading, setReading] = useState<WikiPage | null>(null);
  // A page read on one host isn't the other's.
  useEffect(() => setReading(null), [host]);

  const back = () => (reading ? setReading(null) : home());
  usePageKeys("wiki", { q: back, Escape: back });

  const pick = (r: string) => {
    keepRepo(r);
    setPicked(r);
    setReading(null);
  };

  return (
    <div className="page">
      <header className="topbar">
        <button className="icon-btn" aria-label={reading ? "Back to the wiki" : "Back"} onClick={back}>
          <Back />
        </button>
        <div className="title">
          <h1 className="title-name">{reading ? reading.title : "Memory"}</h1>
          {reading?.summary && <div className="title-sub">{reading.summary}</div>}
        </div>
        <HostPicker />
      </header>
      <MemoryTabs />
      <main className={`inbox ${reading ? "doc-page" : ""}`}>
        <HostGate host={host}>
        {repo === null && list !== null && (
          <>
            <div className="backlog-filter">
              <RepoSelect value="" none="No repository yet" onChange={pick} host={host} />
            </div>
            <EmptyState
              title="No repository to show"
              hint="The wiki is a repository's. Start a session in one, write a backlog item for one, or add one above, and it shows up here."
              action={{ label: "Start a session", run: () => (location.hash = "#/new") }}
            />
          </>
        )}
        {repo === null && list === null && <Loading rows={5} />}
        {repo !== null && reading && <Reader page={reading} />}
        {repo !== null && !reading && (
          <Listing repo={repo} host={host} onPick={pick} onRead={setReading} />
        )}
        </HostGate>
      </main>
    </div>
  );
}

function Listing({
  repo,
  host,
  onPick,
  onRead,
}: {
  repo: string;
  host: string;
  onPick: (repo: string) => void;
  onRead: (page: WikiPage) => void;
}) {
  const { data: listing, failed, reload } = useCached(`wiki:${repo}${atHost(host)}`, () => wikiListing(repo, host), undefined, host);
  const [opening, setOpening] = useState<string | null>(null);

  // A page that comes after you moved on to another wiki, or left, is dropped.
  const shown = useRef(0);
  useEffect(() => {
    setOpening(null);
    return () => void shown.current++;
  }, [repo, host]);

  const read = async (slug: string) => {
    if (opening !== null) return;
    const from = shown.current;
    setOpening(slug);
    try {
      const page = await wikiPage(repo, slug, host);
      if (from === shown.current) onRead(page);
    } catch (e) {
      if (from === shown.current) toast(`Couldn't open it: ${(e as Error).message}`);
    } finally {
      if (from === shown.current) setOpening(null);
    }
  };

  return (
    <>
      <div className="backlog-filter">
        <RepoSelect value={repo} onChange={onPick} host={host} />
      </div>
      {listing === null && (failed ? <ErrorState what="the wiki" why={failed} onRetry={reload} /> : <Loading rows={5} />)}
      {listing !== null && <Actions repo={repo} host={host} listing={listing} />}
      {listing !== null && listing.pages.length === 0 && (
        <EmptyState
          title="No wiki yet"
          hint="Map this repo and an agent explores it and writes pages on how it's built: an overview, then one per part. Every agent started here then gets their index, and reads the pages its task needs instead of exploring from scratch."
        />
      )}
      {listing !== null && listing.pages.length > 0 && (
        <div className="list">
          {listing.pages.map((p) => (
            <button key={p.slug} className="row doc-row" disabled={opening !== null} onClick={() => void read(p.slug)}>
              <span className={p.stale ? "state-tag wiki-stale" : "tag"}>{opening === p.slug ? "opening…" : p.stale ? "stale" : p.slug}</span>
              <span className="row-main">
                <span className="row-name">{p.title}</span>
                <span className="row-sub">{p.stale ? `Stale: ${p.stale}` : p.summary || p.scope.join(", ")}</span>
              </span>
            </button>
          ))}
        </div>
      )}
    </>
  );
}

/** The two ways to start the agent. Each asks a second tap, then opens it. */
function Actions({ repo, host, listing }: { repo: string; host: string; listing: WikiListing }) {
  const [armed, setArmed] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  // An armed button that isn't tapped again goes back to what it was.
  useEffect(() => {
    if (armed === null) return;
    const t = setTimeout(() => setArmed(null), 5000);
    return () => clearTimeout(t);
  }, [armed]);

  const start = async (stale: boolean) => {
    if (busy) return;
    if (armed !== stale) {
      setArmed(stale);
      return;
    }
    setBusy(true);
    try {
      const id = await wikiExplore(repo, stale, host);
      location.hash = sessionHash(id, host);
    } catch (e) {
      toast(`Couldn't start the wiki agent: ${(e as Error).message}`);
      setBusy(false);
      setArmed(null);
    }
  };

  const stale = staleCount(listing);
  const button = (forStale: boolean) => {
    const label = exploreLabel(listing, forStale);
    const sure = armed === forStale;
    return (
      <button
        key={String(forStale)}
        className={sure ? "primary" : "ghost"}
        disabled={busy}
        title={label.confirm}
        onClick={() => void start(forStale)}
      >
        {busy && sure ? "Starting…" : sure ? `${label.confirm} Tap again` : label.button}
      </button>
    );
  };
  return (
    <div className="wiki-actions">
      <span className="digest-about">{wikiSummary(listing)}</span>
      <span className="wiki-buttons">
        {stale > 0 && button(true)}
        {button(false)}
      </span>
    </div>
  );
}

function Reader({ page }: { page: WikiPage }) {
  const covers = page.scope.length ? page.scope.join(", ") : "no paths";
  return (
    <>
      <div className="doc-meta">
        <span className={page.stale ? "state-tag wiki-stale" : "tag"}>{page.stale ? "stale" : page.slug}</span>
        {page.commit ? <code>{page.commit}</code> : null}
        <span className="doc-path">covers {covers}</span>
      </div>
      {page.stale && <p className="wiki-stale-why">Stale: {page.stale}. Check it against the code before relying on it.</p>}
      <Markdown text={page.body} className="doc-body" />
    </>
  );
}
