// Beside the Inbox on a wide screen, the right pane shows the top waiting
// session instead of "No session open" (#248). It moves on to the next only when you
// answered it with a button: after a typed reply you stay (#760).

/** What the pane does now. */
export type Follow =
  /** Open this session in the pane (replacing the history entry). */
  | { open: number }
  /** Leave it as it is. */
  | null;

export interface FollowState {
  /** The session open in the pane, or null on the bare Inbox. */
  open: number | null;
  /** The session the pane opened by itself, still being followed; null once you picked one. */
  followed: number | null;
  /** Waiting sessions, top first. */
  queue: number[];
  /** You have something typed, or the keyboard, in the pane. */
  typing: boolean;
  /** Your last answer to the open session was a button's. */
  pressed: boolean;
}

/**
 * Where the pane goes. On the bare Inbox it opens the top waiting session. On
 * a session it opened itself, once a button's answer stops it waiting it moves to
 * the next that waits; with nothing else waiting it stays put. It never moves while
 * you type, after a typed reply, or away from a session you opened yourself.
 */
export function follow({ open, followed, queue, typing, pressed }: FollowState): Follow {
  if (typing) return null;
  if (open === null) return queue.length ? { open: queue[0] } : null;
  if (open !== followed || !pressed || queue.includes(open)) return null;
  return queue.length ? { open: queue[0] } : null;
}

/** Drafted text in a session's composer, saved by SessionView. */
const draft = (id: number) => {
  try {
    return !!localStorage.getItem(`valk.draft.${id}`);
  } catch {
    return false;
  }
};

/**
 * You're typing in the pane: a field there holds the keyboard with something in it
 * (or is the session's terminal), or the open session `id` has a saved draft.
 */
export function typingIn(id: number | null, pane: Element | null): boolean {
  if (id !== null && draft(id)) return true;
  const el = document.activeElement;
  if (!pane || !el || !pane.contains(el)) return false;
  if (el.classList.contains("typing-field")) return true;
  if (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) return el.value !== "";
  return (el as HTMLElement).isContentEditable;
}
