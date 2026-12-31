import type { Route } from "../App";
import { PAGES } from "../components/Nav";
import { findSession, itemsOn, type State } from "../store";
import { HOME } from "./fleet";
import { HASH } from "./routes";

/** What the browser tab calls a page (#725): the thing open on it, or the page's own
 * name. A doc's or an ended chat's title is only known to its page (`usePageName`). */
export function pageName(r: Route, s: State, hash: string): string {
  const session = (id: number, host: string) => findSession(s, id, host)?.name ?? `Session ${id}`;
  switch (r.page) {
    case "session":
    case "chat-session":
      return session(r.id, r.host);
    case "review":
      return `Changes in ${session(r.id, r.host)}`;
    case "item": {
      if (r.id === null) return "New item";
      const item = itemsOn(s, r.host).find((i) => i.id === r.id);
      return item ? `#${item.number} ${item.title}` : "Backlog";
    }
    case "job":
      return r.name;
    case "job-form":
      return r.name === null ? "New job" : `Edit ${r.name}`;
    case "report":
      return (r.host === HOME ? s.reports : (s.hosts[r.host]?.reports ?? [])).find((x) => x.id === r.id)?.job ?? "Report";
    case "new":
      return "New session";
    case "start":
      return "Start agents";
    case "everyone":
      return "That is everyone";
    case "run":
      return "Review run";
    case "chat-past":
      return "Chat";
    case "doc":
      return "Doc";
    default: {
      // "Memory: Skills" is Skills here: a tab has room for one name.
      const label = PAGES.find((p) => p.hash === hash)?.label ?? { decisions: "Memory", work: "Features", connections: "Connections" }[r.page as string];
      return label?.split(": ").pop() ?? PAGES.find((p) => p.hash === HASH.inbox)!.label;
    }
  }
}
