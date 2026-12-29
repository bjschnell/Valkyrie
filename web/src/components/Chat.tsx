import { useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import type { ChatItem, Moved, SessionInfo } from "../proto";
import {
  blocks,
  cardBody,
  clock,
  diffKind,
  fileLine,
  groupSummary,
  isQuestion,
  TOOL_STATUS_LABEL,
  type ToolItem,
} from "../lib/chat";
import { sessionsOn, useApp } from "../store";
import { isMoveBrief, moveLine, movedFrom, movesOf } from "../lib/moves";
import { HOME, sessionHash } from "../lib/fleet";
import { chatHash } from "../lib/routes";
import type { Chat } from "../lib/chat";
import { Markdown } from "./Markdown";
import { Chevron } from "./icons";
import { DocRefs } from "./docRefs";

/**
 * The session's agent conversation (DESIGN §8.7): what you asked, what it said, and
 * each tool call as a card. Read from the agent's own transcript, so it is the
 * whole conversation, not the screenful the terminal still holds.
 *
 * Runs of tool calls fold into one line ("Ran 6 commands, edited 2 files"). On a
 * phone you want what it said and what it changed; the run is a tap away. The run
 * still going stays open, so you can watch it work.
 */
export function ChatView({
  info,
  host = HOME,
  scroller,
  asking = false,
  onTerminal,
  chat: given,
  moved,
}: {
  info: SessionInfo | undefined;
  /** The machine it's on: what it links to is there too. */
  host?: string;
  scroller: RefObject<HTMLDivElement | null>;
  /** Its answer panel is under this, so what it waits for isn't said here too. */
  asking?: boolean;
  onTerminal: () => void;
  /** Another conversation than the open session's: a tile's on Watch. */
  chat?: Chat | null;
  /** An ended chat's moves (#511), when `chat` is one read back. */
  moved?: Moved[];
}) {
  const open = useApp((s) => s.chat);
  const chat = given === undefined ? open : given;
  const now = useApp((s) => s.now);
  const sessions = useApp((s) => sessionsOn(s, host));
  const from = info && given === undefined ? movedFrom(info, sessions) : null;
  const moves =
    moved !== undefined
      ? movesOf(moved, sessions)
      : info?.kind === "chat" && given === undefined
        ? movesOf(info.moved_to, sessions, info.id)
        : [];
  const stick = useRef(true);
  const list = useMemo(() => blocks(chat?.items ?? []), [chat]);
  const working = info?.status.state === "working";
  const waiting = info?.status.state === "needs_input" || info?.status.state === "blocked";

  // Its height when it was last measured. A scroll event after that changed is
  // the answer panel coming or going under it, not you scrolling away (#710).
  const height = useRef(0);

  const onScroll = () => {
    const el = scroller.current;
    if (el && el.clientHeight === height.current) stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
  };
  useLayoutEffect(() => {
    // Another conversation is opening, and it opens at its end wherever you left this one.
    if (!chat) stick.current = true;
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [chat, working, waiting, scroller, moves.length]);
  const loaded = chat !== null;
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const resized = () => {
      height.current = el.clientHeight;
      if (stick.current) el.scrollTop = el.scrollHeight;
    };
    resized();
    const watch = new ResizeObserver(resized);
    watch.observe(el);
    return () => watch.disconnect();
  }, [scroller, loaded]);

  if (!chat) return <div ref={scroller} className="chat loading">Opening…</div>;
  if (chat.missing && chat.items.length === 0) {
    return (
      <div ref={scroller} className="chat empty">
        <p>No conversation to show yet.</p>
        <p className="muted">
          Chat reads Claude Code's, Codex's, pi's and Copilot's own transcripts. This session hasn't named one, so start a
          prompt, or use the terminal.
        </p>
        {/* On Watch, one of several: not the view's primary button (rule 2). */}
        <button className={given === undefined ? "primary" : "ghost"} onClick={onTerminal}>
          {given === undefined ? "Show the terminal" : "Open it"}
        </button>
      </div>
    );
  }

  return (
    <div ref={scroller} className="chat" onScroll={onScroll}>
      <div className="chat-inner">
        {chat.more && <div className="chat-more">Earlier messages aren't loaded</div>}
        {list.map((b, i) =>
          b.k === "tools" ? (
            <ToolGroup key={b.id} tools={b.tools} live={working && i === list.length - 1} />
          ) : (
            <Entry key={b.item.id} item={b.item} now={now} from={from} host={host} />
          ),
        )}
        {working && (
          <div className="chat-working">
            <span className="spin" /> Working…
          </div>
        )}
        {info?.status.state === "review_ready" && (
          <div className="chat-done">
            Finished.{" "}
            <a className="link" href={sessionHash(info.id, host, true)}>
              Review the changes
            </a>
          </div>
        )}
        {waiting && !asking && (
          <div className="chat-waiting">
            Waiting on you{info?.status.summary ? `: ${info.status.summary}` : ""}.{" "}
            <button className="link" onClick={onTerminal}>
              Open the terminal
            </button>
          </div>
        )}
        {moves.length > 0 && (
          <div className="chat-moved">
            {moves.map((m, i) => (
              <div className="chat-mark" key={i}>
                {m.live ? <a href={sessionHash(m.session, host)}>{moveLine(m)} →</a> : <span>{moveLine(m)}</span>}
              </div>
            ))}
            <div className="muted msg-time">What you say here from now on doesn't reach {moves.length === 1 ? "it" : "them"}.</div>
          </div>
        )}
      </div>
    </div>
  );
}

function Entry({ item, now, from, host }: { item: ChatItem; now: number; from: ReturnType<typeof movedFrom>; host: string }) {
  switch (item.k) {
    case "user":
      // A session moved from a chat (#497) opens on a pointer to its brief.
      if (from && isMoveBrief(item.text))
        return (
          <div className="moved-card">
            <div className="moved-card-title">Moved from chat '{from.name}'</div>
            <div className="moved-card-sub">
              It starts on the summary you reviewed{from.chat !== null && (
                <>
                  {" · "}
                  <a href={chatHash(from.chat, host)}>open the chat</a>
                </>
              )}
            </div>
          </div>
        );
      return (
        <div className="msg msg-user">
          <div className="bubble">{item.text}</div>
          <div className="msg-time">{clock(item.at, now)}</div>
        </div>
      );
    case "say":
      return (
        <div className="msg msg-say">
          <Markdown text={item.text} />
        </div>
      );
    case "mark":
      return (
        <div className="chat-mark">
          <span>{item.text}</span>
          {item.at && <span className="muted"> · {clock(item.at, now)}</span>}
        </div>
      );
    case "tool":
      return <ToolCard card={item} />;
  }
}

function ToolGroup({ tools, live }: { tools: ToolItem[]; live: boolean }) {
  const [open, setOpen] = useState<boolean | null>(null);
  const shown = open ?? live;
  const running = tools.some((t) => t.status === "running");
  return (
    <div className={`tool-group ${shown ? "open" : ""}`}>
      <button className="tool-group-head" aria-expanded={shown} onClick={() => setOpen(!shown)}>
        <Chevron />
        <span className="tool-group-line">{groupSummary(tools)}</span>
        {running && <span className="spin" />}
      </button>
      {shown && (
        <div className="tool-group-body">
          {tools.map((t) => (
            <ToolCard key={t.id} card={t} />
          ))}
        </div>
      )}
    </div>
  );
}

/**
 * One tool call, closed by default: which tool, what it touched, how it went. The
 * status is a word, not only a colour; `denied` matters most, since the agent
 * carried on without it.
 */
function ToolCard({ card }: { card: ToolItem }) {
  const [open, setOpen] = useState(() => isQuestion(card));
  const body = cardBody(card);
  const file = fileLine(card);
  return (
    <div className={`tool-card tool-${card.status}`}>
      <button className="tool-head" onClick={() => setOpen((v) => !v)} disabled={!body} aria-expanded={body ? open : undefined}>
        <span className="tool-name">{card.tool}</span>
        {file ? (
          <span className="tool-summary">
            <span className="tool-file">{file.name}</span>
            {file.lines !== null && <span className="diff-add"> +{file.lines}</span>}
            {(file.added > 0 || file.removed > 0) && (
              <>
                <span className="diff-add"> +{file.added}</span>
                <span className="diff-del"> −{file.removed}</span>
              </>
            )}
            {file.dir && <span className="tool-dir"> {file.dir}</span>}
          </span>
        ) : (
          <span className="tool-summary">{card.summary}</span>
        )}
        <span className="tool-status">
          {card.status === "running" ? <span className="spin" /> : TOOL_STATUS_LABEL[card.status]}
        </span>
      </button>
      {open && body && (
        <div className="tool-body">
          {body.map((part) => (
            <pre key={part.label} className={`tool-pre ${part.label}`} aria-label={part.label}>
              {part.label === "diff" ? <Diff text={part.text} /> : <DocRefs text={part.text} />}
            </pre>
          ))}
        </div>
      )}
    </div>
  );
}

function Diff({ text }: { text: string }) {
  return (
    <>
      {text.split("\n").map((line, i) => (
        <span key={i} className={`diff-${diffKind(line)}`}>
          {line}
          {"\n"}
        </span>
      ))}
    </>
  );
}

