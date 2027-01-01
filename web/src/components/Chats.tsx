// Chat (#452): a section of its own for the assistant's chats, apart from the
// Inbox's work. Its list holds the live chats and the past ones, newest first
// by day, a reply you haven't opened in bold. `/` searches every chat, `n`
// starts one in the one home composer with its place on Chat. A chat opens in
// the Chat view beside the list on a desktop, over it on a phone. Personal job
// runs still going (#529) head the list under Job runs; their reports (#526)
// sit in a Reports group above the chats, unread ones bold. Runs, reports and
// chats are every connected host's (#530), each tagged; a new chat starts on
// the chat host the settings name.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useCached } from "../cache";
import { allChatRows, chatHits, groupChats, liveOf, pastKeyOf, type ChatRow, type HostChats } from "../lib/chats";
import { composing } from "../lib/keys";
import { HOME, sessionHash, sessionKey } from "../lib/fleet";
import { chatRuns } from "../lib/runs";
import { chatReports, reportHash } from "../lib/reports";
import { usePageKeys } from "../lib/pageKeys";
import { chatHash, HASH, pastChatHash } from "../lib/routes";
import { age } from "../lib/time";
import { stateLabel, type ChatSettings, type PastSession, type SearchHit, type SessionInfo } from "../proto";
import { chatSettings, farPastSessions, pastSessions, searchEverywhere, setChatHost, setChatSettings, toast, useApp } from "../store";
import { StateIcon } from "./bits";
import { Composer, focusComposer } from "./Composer";
import { HostTag, openPairing, PairRow, useFleet, useUnpaired } from "./Connections";
import { HostGate } from "./HostPicker";
import { Check, Search } from "./icons";
import { SessionView } from "./SessionView";
import { EmptyState } from "./states";
import { PastChatView } from "./PastChat";
import { ReportRow } from "./Reports";
import { useWide } from "./Terminal";

/** Opens a chat: a live one at once, an ended one to read; a reply there
 * starts it again (#498). */
function openRow(r: { session: { id: number } | null; past: string | null; host: string }) {
  if (r.session) location.hash = chatHash(r.session.id, r.host);
  else if (r.past) location.hash = pastChatHash(r.past, r.host);
}

/** A personal job's live run (#529): its state, job and what it's doing. It
 * opens as a session, not a chat. */
function RunRow({ s, host, picked, now }: { s: SessionInfo; host: string; picked: boolean; now: number }) {
  return (
    <div className={`row-slot ${picked ? "picked" : ""}`} data-pick>
      <button className={`row ${picked ? "picked" : ""}`} onClick={() => (location.hash = sessionHash(s.id, host))}>
        <StateIcon state={s.status.state} />
        <span className="row-main">
          <span className="row-name">{s.unattended?.job}</span>
          <span className="row-sub">
            <HostTag host={host} />
            {[stateLabel(s.status.state), s.status.summary].filter(Boolean).join(" · ")}
          </span>
        </span>
        <span className="row-age">{age(s.created_unix * 1000, now)}</span>
      </button>
    </div>
  );
}

/** What a search hit opens. */
const hitRow = ({ hit: h, host }: { hit: SearchHit; host: string }) => ({
  session: h.session != null && h.ended_ms == null ? { id: h.session } : null,
  past: h.key,
  host,
});

/** A job run's key in the list: the session, and when it started, as its report
 * names it. */
const runKey = (id: number, started: number, host: string) => `r${sessionKey(id, host)} ${started}`;

const NO_PAST: PastSession[] = [];

/** The Chat section; `open` is the live chat on show, `past` the ended one,
 * either on `host`. */
export function ChatSection({ open, past: pastKey = null, host = HOME }: { open: number | null; past?: string | null; host?: string }) {
  const wide = useWide();
  const sessions = useApp((s) => s.sessions);
  const now = useApp((s) => s.now);
  const status = useApp((s) => s.status);
  const hosts = useApp((s) => s.hosts);
  const chatHost = useApp((s) => s.chatHost);
  // Home's draws without waiting on another host's answer.
  const { data: homePast, reload: reloadHome } = useCached("past", () => pastSessions());
  const { data: farPast, reload: reloadFar } = useCached("past-far", farPastSessions);
  const reload = useCallback(async () => void (await Promise.all([reloadHome(), reloadFar()])), [reloadHome, reloadFar]);
  const { data: settings } = useCached(chatSettingsKey(chatHost), () => chatSettings(chatHost), undefined, chatHost);
  const chats: HostChats[] = useMemo(
    () => [
      { host: HOME, sessions, past: homePast ?? NO_PAST },
      ...Object.entries(hosts)
        .filter(([, h]) => h.status === "open")
        .map(([name, h]) => ({ host: name, sessions: h.sessions, past: farPast?.[name] ?? NO_PAST })),
    ],
    [sessions, homePast, hosts, farPast],
  );
  // A chat that ended since, or a host that connected: the list picks up its
  // past ones.
  const live = chats.map((h) => `${h.host}:${h.sessions.filter((s) => s.kind === "chat" && s.exited === null).length}`).join();
  useEffect(() => {
    if (status === "open") void reload();
  }, [status, live, reload]);
  const rows = useMemo(() => allChatRows(chats), [chats]);
  // Personal job runs' reports (#526), home's and every connected host's.
  const homeReports = useApp((s) => s.reports);
  const reports = useMemo(
    () =>
      chatReports(
        homeReports,
        Object.entries(hosts)
          .filter(([, h]) => h.status === "open")
          .map(([host, h]) => ({ host, reports: h.reports })),
      ),
    [homeReports, hosts],
  );
  // Their runs still going (#529), the same hosts'.
  const runs = useMemo(
    () =>
      chatRuns(
        { sessions, reports: homeReports },
        Object.entries(hosts)
          .filter(([, h]) => h.status === "open")
          .map(([host, h]) => ({ host, sessions: h.sessions, reports: h.reports })),
      ),
    [sessions, homeReports, hosts],
  );
  // The hosts whose chats, runs and reports are missing here head it all (#554).
  const unpaired = useUnpaired();
  // Where the runs, the reports and the chats start in what j/k go through.
  const runsAt = unpaired.length;
  const reportsAt = runsAt + runs.length;
  const chatsAt = reportsAt + reports.length;
  // Reading an ended chat clears its unread mark in the daemon: drawn read
  // while it's open, and the list read again once you leave it (#498).
  useEffect(() => {
    if (pastKey === null) return;
    return () => void reload();
  }, [pastKey, reload]);
  // The open chat ended (it idled, #498): its past row takes its place.
  const shown = useRef<{ s: SessionInfo; host: string } | null>(null);
  const mine = chats.find((h) => h.host === host);
  const openInfo = open === null ? undefined : mine?.sessions.find((s) => s.id === open);
  if (openInfo) shown.current = { s: openInfo, host };
  const connected = mine !== undefined;
  useEffect(() => {
    const was = shown.current;
    // A host that dropped lists nothing: that isn't its chat ending.
    if (!connected || open === null || !was || was.s.id !== open || was.host !== host || (openInfo && openInfo.exited === null)) return;
    const key = pastKeyOf(was.s, mine.past);
    if (key) location.replace(pastChatHash(key, host));
  }, [open, host, openInfo, mine, connected]);
  // A push names a chat by its key (#530): one still running opens live.
  useEffect(() => {
    if (pastKey === null || !mine) return;
    const id = liveOf(pastKey, mine.sessions, mine.past);
    if (id !== null) location.replace(chatHash(id, host));
  }, [pastKey, host, mine]);

  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<{ hit: SearchHit; host: string }[] | null>(null);
  // The hosts a search didn't reach, a line each.
  const [missing, setMissing] = useState<{ host: string; line: string }[]>([]);
  // The picked row, by what it is and where it was last; a live chat's session
  // too, to know its past row by once it ends.
  const [at, setAt] = useState<{ key: string; i: number; chat: ChatRow | null } | null>(null);
  const searchBox = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const q = query.trim();
    if (!q) return setHits(null);
    let gone = false;
    const t = setTimeout(() => {
      // Every session's history is searched, on every host; the chats are kept.
      searchEverywhere(q, null, 300)
        .then((r) => {
          if (gone) return;
          setHits(chatHits(r.hits));
          setMissing(r.missing);
        })
        .catch((e) => !gone && toast(`Search failed: ${(e as Error).message}`));
    }, 200);
    return () => {
      gone = true;
      clearTimeout(t);
    };
  }, [query]);
  useEffect(() => setAt(null), [query]);

  const searching = hits !== null;
  // j/k go through the hosts to pair, the job runs, the reports, then the chats, as they're drawn.
  const order = searching
    ? hits.map((h) => `h${h.hit.key}@${h.host}`)
    : [
        ...unpaired.map((h) => `u${h}`),
        ...runs.map(({ s, host }) => runKey(s.id, s.created_unix, host)),
        ...reports.map(({ r, host }) => `p${sessionKey(r.id, host)}`),
        ...rows.map((r) => `c${r.key}`),
      ];
  const count = order.length;
  // The pick stays on its row when others land above it (#545). A run that
  // ended is its report now, and a chat that ended its past row (#776): until
  // that's read, nothing is picked. Another row that's gone leaves the pick
  // where it was.
  const mark = (i: number) => {
    const r = searching ? undefined : rows[i - chatsAt];
    return { key: order[i], i, chat: r?.session ? r : null };
  };
  const whereNow = ({ key, i, chat }: { key: string; i: number; chat: ChatRow | null }) => {
    if (order[i] === key) return i;
    const same = order.indexOf(key);
    if (same >= 0) return same;
    if (chat?.session && !searching) {
      const ended = pastKeyOf(chat.session, chats.find((h) => h.host === chat.host)?.past ?? NO_PAST);
      const now = ended === null ? -1 : rows.findIndex((r) => r.past === ended && r.host === chat.host);
      return now < 0 ? -1 : chatsAt + now;
    }
    const filed = searching ? -1 : reports.findIndex(({ r, host }) => runKey(r.session, r.started, host) === key);
    return filed >= 0 ? reportsAt + filed : Math.min(i, count - 1);
  };
  const sel = at ? whereNow(at) : -1;
  if (at && sel >= 0 && (sel !== at.i || order[sel] !== at.key)) setAt(mark(sel));
  // j and k go on from where a chat that just ended was: the next row is there now.
  const gone = at && sel < 0 ? at.i : null;
  const pick = (i: number) => {
    const next = Math.max(0, Math.min(count - 1, i));
    setAt(count ? mark(next) : null);
    document.querySelectorAll<HTMLElement>(".chat-list [data-pick]")[next]?.scrollIntoView({ block: "nearest" });
  };
  const enter = () => {
    if (sel < 0) return;
    if (searching) {
      const h = hits[sel];
      if (h) openRow(hitRow(h));
    } else if (sel < runsAt) {
      openPairing(unpaired[sel]);
    } else if (sel < reportsAt) {
      const { s, host } = runs[sel - runsAt];
      location.hash = sessionHash(s.id, host);
    } else if (sel < chatsAt) {
      const { r, host } = reports[sel - reportsAt];
      location.hash = reportHash(r.id, host);
    } else if (rows[sel - chatsAt]) openRow(rows[sel - chatsAt]);
  };
  usePageKeys(
    "chat",
    {
      j: () => pick(gone ?? sel + 1),
      k: () => pick((gone ?? sel) - 1),
      Enter: enter,
      "/": () => searchBox.current?.focus(),
      n: () => {
        if (open !== null) location.hash = HASH.chat;
        focusComposer();
      },
      Escape: () => {
        if (query) setQuery("");
        else if (at) setAt(null);
        else if (open !== null || pastKey !== null) location.hash = HASH.chat;
      },
    },
    { blurOnEscape: true },
  );

  // A phone shows the open chat over the list.
  if (!wide && open !== null) return <SessionView id={open} host={host} />;
  const pastRow = pastKey === null ? undefined : rows.find((r) => r.past === pastKey && r.host === host);
  if (!wide && pastKey !== null) return <PastChatView chatKey={pastKey} host={host} row={pastRow} />;

  const folder = settings ? `${settings.folder.replace(/^\/home\/[^/]+/, "~")}` : "the home folder";
  const where = chatHost === HOME ? folder : `${folder} on ${chatHost}`;
  const list = (
    <div className={`page chat-page ${wide ? "chat-side" : ""}`}>
      <header className="topbar">
        <div className="title">
          <h1 className="title-name">Chat</h1>
        </div>
        <button
          className="primary chat-new"
          onClick={() => {
            if (open !== null) location.hash = HASH.chat;
            focusComposer();
          }}
        >
          New chat {wide && <kbd>n</kbd>}
        </button>
      </header>
      <div className="chat-search">
        <Search />
        <input
          ref={searchBox}
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !composing(e)) {
              e.preventDefault();
              e.currentTarget.blur();
              if (count) pick(0);
            }
          }}
          placeholder="Search chats"
          aria-label="Search chats"
        />
        {!query && wide && <kbd>/</kbd>}
      </div>
      <main className={`inbox chat-list ${wide ? "" : "with-composer"}`}>
        {searching ? (
          <section>
            <h2 className="section-title">
              {hits.length === 1 ? "1 chat" : `${hits.length} chats`}
            </h2>
            <div className="list">
              {hits.map((h, i) => (
                <HitRow key={`${h.hit.key}@${h.host}`} h={h} picked={i === sel} now={now} />
              ))}
              {hits.length === 0 && <EmptyState title="No chat matches" hint="Searches every connected host's chats, open or ended." />}
              {missing.map((m) => (
                <p key={m.host} className="muted chat-missing" role="status">
                  {m.line}
                </p>
              ))}
            </div>
          </section>
        ) : (
          <>
            {unpaired.length > 0 && (
              <div className="list">
                {unpaired.map((host, i) => (
                  <PairRow key={host} host={host} picked={i === sel} />
                ))}
              </div>
            )}
            {runs.length > 0 && (
              <section>
                <h2 className="section-title">Job runs</h2>
                <div className="list">
                  {runs.map(({ s, host }, i) => (
                    <RunRow key={`r${sessionKey(s.id, host)}`} s={s} host={host} picked={runsAt + i === sel} now={now} />
                  ))}
                </div>
              </section>
            )}
            {reports.length > 0 && (
              <section>
                <h2 className="section-title">Reports</h2>
                <div className="list">
                  {reports.map(({ r, host }, i) => (
                    <ReportRow key={`p${sessionKey(r.id, host)}`} r={r} host={host} picked={reportsAt + i === sel} />
                  ))}
                </div>
              </section>
            )}
            {rows.length === 0 ? (
              <EmptyState title="No chats yet" hint={`A chat runs in ${where} on ${settings ? `${settings.agent} · ${settings.model || "its default"}` : "the default agent"}. Ask anything below.`} />
            ) : (
              groupChats(rows, now).map((g) => (
                <section key={g.group}>
                  <h2 className="section-title">{g.group}</h2>
                  <div className="list">
                    {g.rows.map((r) => (
                      <ChatRowView
                        key={r.key}
                        r={r === pastRow ? { ...r, unread: false } : r}
                        picked={chatsAt + rows.indexOf(r) === sel}
                        current={r === pastRow || (open !== null && r.session?.id === open && r.host === host)}
                        now={now}
                      />
                    ))}
                  </div>
                </section>
              ))
            )}
          </>
        )}
      </main>
      {!wide && <Composer phone chat />}
    </div>
  );
  if (!wide) return list;
  return (
    <div className="split chat-split">
      {list}
      <div className="split-pane">
        {open !== null ? (
          <SessionView id={open} host={host} />
        ) : pastKey !== null ? (
          <PastChatView chatKey={pastKey} host={host} row={pastRow} />
        ) : (
          <div className="home-pane">
            <div className="home-center">
              <div className="home-head">
                <h1 className="home-title">Ask anything</h1>
                <p className="home-sub">
                  A chat runs in {where} with the short start. When it turns into work on a repo, start it there.
                </p>
              </div>
              <Composer chat />
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function ChatRowView({ r, picked, current, now }: { r: ChatRow; picked: boolean; current: boolean; now: number }) {
  const fleet = useFleet();
  return (
    <div className={`row-slot ${picked ? "picked" : ""}`} data-pick>
      <button
        className={`row chat-row ${picked ? "picked" : ""} ${current ? "current" : ""} ${r.unread ? "unread" : ""}`}
        aria-current={current || undefined}
        onClick={() => openRow(r)}
      >
        {r.session ? <StateIcon state={r.session.status.state} /> : <StateIcon state="exited" />}
        <span className="row-main">
          <span className="row-name">{r.title}</span>
          {(r.line || fleet) && (
            <span className="row-sub">
              <HostTag host={r.host} />
              {r.line}
            </span>
          )}
          {r.cannot && <span className="row-sub">can't start again: {r.cannot}</span>}
        </span>
        <span className="row-age">{age(r.at, now)}</span>
      </button>
    </div>
  );
}

function HitRow({ h: found, picked, now }: { h: { hit: SearchHit; host: string }; picked: boolean; now: number }) {
  const h = found.hit;
  return (
    <div className={`row-slot ${picked ? "picked" : ""}`} data-pick>
      <button
        className={`row chat-row ${picked ? "picked" : ""}`}
        onClick={() => openRow(hitRow(found))}
      >
        <StateIcon state={h.session != null && h.ended_ms == null ? "idle" : "exited"} />
        <span className="row-main">
          <span className="row-name">{h.what || "Chat"}</span>
          <span className="row-sub">
            <HostTag host={found.host} />
            {h.snippet}
          </span>
        </span>
        <span className="row-age">{age(h.at_ms, now)}</span>
      </button>
    </div>
  );
}

const CHAT_AGENT_CHOICES = ["claude", "codex", "pi", "copilot"];

/** Where `chatSettings` of `host` is kept. */
export const chatSettingsKey = (host: string) => `chat-settings@${host}`;

/** Settings' Chat group (#452): the machine new chats start on (#530), then
 * that machine's own settings. */
export function ChatSettingsSection() {
  const host = useApp((s) => s.chatHost);
  const hosts = useApp((s) => s.hosts);
  const [error, setError] = useState<string | null>(null);
  const names = Object.keys(hosts);
  const pick = (to: string) =>
    setChatHost(to)
      .then(() => setError(null))
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  return (
    <>
      {names.length > 0 && (
        <section>
          <h2 className="section-title">Chat host</h2>
          <div className="list" role="radiogroup" aria-label="Chat host">
            {[HOME, ...names].map((h) => (
              <button key={h} className="row" role="radio" aria-checked={host === h} onClick={() => host !== h && void pick(h)}>
                <span className="row-main">
                  <span className="row-name">{h === HOME ? "home" : h}</span>
                  <span className="row-sub">{h === HOME ? "New chats start on this machine" : `New chats start on ${h}, with its settings`}</span>
                </span>
                <span className="look-check">{host === h && <Check />}</span>
              </button>
            ))}
          </div>
          {error && (
            <p className="muted chat-missing" role="status">
              Couldn't change it: {error}
            </p>
          )}
        </section>
      )}
      <HostGate host={host} onHome={() => void pick(HOME)} homeLabel="Chat on home instead">
        <HostChatSettings key={host} host={host} />
      </HostGate>
    </>
  );
}

/** Where chats run on `host`, on what, and as which account. Each field saves
 * when you leave it; the daemon's refusal shows under it. */
function HostChatSettings({ host }: { host: string }) {
  const { data, reload } = useCached(chatSettingsKey(host), () => chatSettings(host), undefined, host);
  const [draft, setDraft] = useState<{ folder: string; model: string; env: string; idle: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (data)
      setDraft({
        folder: data.folder,
        model: data.model,
        env: data.env === "inherit" ? "" : "file" in data.env ? data.env.file : "",
        idle: String(data.idle_minutes),
      });
  }, [data]);
  if (!data || !draft) return null;
  const save = (next: Partial<ChatSettings>) =>
    setChatSettings({ ...data, ...next }, host)
      .then(() => {
        setError(null);
        void reload();
      })
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  const enter = (f: () => void) => (e: React.KeyboardEvent) => {
    if (e.key === "Enter" && !composing(e)) {
      e.preventDefault();
      f();
    }
  };
  const saveFolder = () => draft.folder.trim() !== data.folder && void save({ folder: draft.folder.trim() });
  const saveModel = () => draft.model.trim() !== data.model && void save({ model: draft.model.trim() });
  const saveIdle = () => {
    const n = Number(draft.idle.trim());
    if (!Number.isInteger(n) || n < 0) return setError("End idle chats after: a whole number of minutes, 0 for never");
    if (n !== data.idle_minutes) void save({ idle_minutes: n });
  };
  const env = draft.env.trim();
  const saveEnv = () => {
    const next: ChatSettings["env"] = env ? { file: env } : "inherit";
    if (JSON.stringify(next) !== JSON.stringify(data.env)) void save({ env: next });
  };
  return (
    <section>
      <h2 className="section-title">Chat{host === HOME ? "" : ` on ${host}`}</h2>
      <div className="list" role="radiogroup" aria-label="Chat agent">
        {CHAT_AGENT_CHOICES.map((a) => (
          <button key={a} className="row" role="radio" aria-checked={data.agent === a} onClick={() => data.agent !== a && void save({ agent: a })}>
            <span className="row-main">
              <span className="row-name">{a}</span>
            </span>
            <span className="look-check">{data.agent === a && <Check />}</span>
          </button>
        ))}
      </div>
      <div className="web-fields">
        <label className="field">
          <span className="field-label">Home folder</span>
          <input
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            value={draft.folder}
            onChange={(e) => setDraft({ ...draft, folder: e.target.value })}
            onBlur={saveFolder}
            onKeyDown={enter(saveFolder)}
          />
        </label>
        <label className="field">
          <span className="field-label">Model</span>
          <input
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            placeholder="the agent's default"
            value={draft.model}
            onChange={(e) => setDraft({ ...draft, model: e.target.value })}
            onBlur={saveModel}
            onKeyDown={enter(saveModel)}
          />
        </label>
        <label className="field">
          <span className="field-label">Account env file</span>
          <input
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            placeholder="none: the agent's own login"
            value={draft.env}
            onChange={(e) => setDraft({ ...draft, env: e.target.value })}
            onBlur={saveEnv}
            onKeyDown={enter(saveEnv)}
          />
        </label>
        <label className="field">
          <span className="field-label">End idle chats after (minutes)</span>
          <input
            inputMode="numeric"
            placeholder="0: never"
            value={draft.idle}
            onChange={(e) => setDraft({ ...draft, idle: e.target.value })}
            onBlur={saveIdle}
            onKeyDown={enter(saveIdle)}
          />
        </label>
      </div>
      {error && (
        <div className="list">
          <div className="row" role="status">
            <span className="row-main">
              <span className="row-name">Couldn't change it</span>
              <span className="row-sub">{error}</span>
            </span>
          </div>
        </div>
      )}
    </section>
  );
}
