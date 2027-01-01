// An ended chat (#498): Valkyrie ends a chat's agent once it has idled, and
// opening its row shows the conversation from the agent's own transcript
// without starting anything. A reply starts it again on its conversation, on
// the account it ran on, with what you typed as the first message; then the
// live chat takes this view's place.

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ChatRow } from "../lib/chats";
import { fitText } from "../lib/fitText";
import { usePageName } from "../lib/badge";
import { composing } from "../lib/keys";
import { chatHash, HASH } from "../lib/routes";
import { age } from "../lib/time";
import { HostTag } from "./Connections";
import { closePast, openPast, resume, toast, useApp } from "../store";
import { ChatView } from "./Chat";
import { MicButton } from "./Mic";
import { Back, Send } from "./icons";
import { useWide } from "./Terminal";
import { HostGate } from "./HostPicker";

/** `host`: the chat's machine (#530); it is read, and starts again, there. */
export function PastChatView({ chatKey, host, row }: { chatKey: string; host: string; row: ChatRow | undefined }) {
  const wide = useWide();
  const now = useApp((s) => s.now);
  const past = useApp((s) => s.pastChat);
  const scroller = useRef<HTMLDivElement>(null);
  useEffect(() => {
    openPast(chatKey, host);
    return () => closePast();
  }, [chatKey, host]);
  const chat = past?.key === chatKey && past.host === host ? past.chat : null;
  const cannot = row?.cannot ?? null;
  usePageName(row?.title);

  return (
    <div className="page session">
      <header className="topbar">
        {!wide && (
          <button className="icon-btn" aria-label="Back" onClick={() => (location.hash = HASH.chat)}>
            <Back />
          </button>
        )}
        <div className="title">
          <h1 className="title-name">{row?.title ?? "Chat"}</h1>
          <div className="title-sub">
            <HostTag host={host} />
            ended{row?.idled ? " · idle" : ""}
            {row && <span className="muted"> · {age(row.at, now)}</span>}
          </div>
        </div>
      </header>
      <div className="session-main">
        <HostGate host={host} onHome={() => (location.hash = HASH.chat)} homeLabel="All chats">
        {chat?.missing && chat.items.length === 0 ? (
          <div ref={scroller} className="chat empty">
            <p>No conversation to show.</p>
            <p className="muted">Its agent never said where it keeps this one. A reply still starts it again.</p>
          </div>
        ) : (
          <ChatView info={undefined} host={host} scroller={scroller} onTerminal={() => {}} chat={chat} moved={row?.moved ?? []} />
        )}
        </HostGate>
      </div>
      <footer className="dock chat-dock">
        <p className="dock-note muted" role="status">
          {cannot ? `Can't start it again: ${cannot}.` : "Its agent has stopped. A reply starts it again."}
        </p>
        {!cannot && <Reply chatKey={chatKey} host={host} />}
      </footer>
    </div>
  );
}

function Reply({ chatKey, host }: { chatKey: string; host: string }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    fitText(el, 160);
  }, [text]);
  const send = async () => {
    const said = text.trim();
    if (!said || busy) return;
    setBusy(true);
    try {
      location.hash = chatHash(await resume(chatKey, said, host), host);
    } catch (e) {
      toast(`Couldn't start the chat again: ${(e as Error).message}`);
      setBusy(false);
    }
  };
  return (
    <form
      className="composer"
      aria-busy={busy}
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <textarea
        ref={area}
        rows={1}
        value={text}
        disabled={busy}
        placeholder="Reply"
        enterKeyHint="send"
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !composing(e) && window.matchMedia("(pointer: fine)").matches) {
            e.preventDefault();
            void send();
          }
          if (e.key === "Escape" && !composing(e)) area.current?.blur();
        }}
      />
      <MicButton value={text} onChange={setText} />
      <button className="send" aria-label="Send" disabled={busy || !text.trim()}>
        {busy ? <span className="spin" /> : <Send />}
      </button>
    </form>
  );
}
