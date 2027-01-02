// Flow (backlog #538): the work in flight as a graph. Mirrors `valkyrie_proto::flow`:
// each feature is an orchestrator with a branch for every piece under way, each item
// on its own is one branch, and every branch runs through the same four stages.
import type { Item, PieceReview, QueueItem, SessionInfo, Stage, WatchedPr } from "../proto";
import { movedOn } from "./tiles";
import { agentFiled, features, kept, lane, liveSession, order, refFrom, rowState, waitingOn, type Stands } from "./backlog";

/** Finished pieces a feature still draws; the rest are a count. */
export const FINISHED_DRAWN = 3;
/** Pieces nobody has started that a panel names; the rest are a count. */
export const AHEAD_DRAWN = 5;

export const STAGES = ["Design", "In progress", "PR open", "Done"] as const;
const DESIGN = 0;
const BUILDING = 1;
const PR_OPEN = 2;
const DONE = 3;

/** A wrap-up's eight stages, folded into the four. */
const FOLD: Record<Stage, number> = {
  shaping: DESIGN,
  planning: DESIGN,
  building: BUILDING,
  verifying: BUILDING,
  in_pr: PR_OPEN,
  your_review: PR_OPEN,
  merged: DONE,
  shipped: DONE,
};

/** Whose move it is at a branch's current stage. `working` only while a turn runs.
 * `stopped`: its work ended partway. `review`: its agent finished with no pull request
 * to say so (a spike, say), or nobody is on it, so what it left is yours to look at. */
export type FlowState = "working" | "waiting" | "needs" | "blocked" | "stopped" | "review" | "done";

export interface Branch {
  item: Item;
  /** The live session on it. */
  session: SessionInfo | null;
  /** Its place in `STAGES`. */
  stage: number;
  state: FlowState;
  /** What it's doing, or what it waits for; may be empty. For `review`, how the agent
   * left it, which `flowLine` leaves out. */
  detail: string;
  /** When it entered `state` (ms since the epoch), where that's known. */
  since: number | null;
}

export interface Panel {
  /** `feature`: an item with pieces, whose live session is the orchestrator.
   * `chain`: items after one another with nothing over them. `single`: one item. */
  kind: "feature" | "chain" | "single";
  root: Item;
  /** A feature's orchestrator; null when there's none, which shows as off. */
  orchestrator: Branch | null;
  /** What's under way, the oldest first, then the newest finished. */
  branches: Branch[];
  /** Finished pieces not drawn. */
  finished: number;
  /** Pieces nobody has started, in the order to work them. */
  unstarted: Item[];
}

export interface Seen {
  items: Item[];
  sessions: SessionInfo[];
  boot: number;
  /** The supervisor's flags, by session: the reason each shows. */
  flags: Map<number, string>;
  /** The PR poll's last read; empty until it's asked for. */
  prs: WatchedPr[];
  now: number;
}

const closed = (i: Item) => i.status === "shipped" || i.status === "dropped";
/** Under way: started or with a pull request, accepted, and not finished. */
export const inFlight = (i: Item) => (i.status === "open" || agentFiled(i)) && (!!i.pr || !!i.sessions?.length);

/** Every panel: the features first, then the items on their own, each in the order
 * to work them. */
export function flow(seen: Seen): Panel[] {
  const { items } = seen;
  const work = order(items);
  const ids = new Set(items.map((i) => i.id));
  const pieces = new Map<number, Item[]>();
  for (const i of items) {
    if (i.parent != null && ids.has(i.parent) && i.parent !== i.id) pieces.set(i.parent, [...(pieces.get(i.parent) ?? []), i]);
  }
  const grouped = new Set<number>();
  const heads: Panel[] = [];
  for (const root of items) {
    const under = pieces.get(root.id);
    if (!under) continue;
    grouped.add(root.id);
    for (const i of under) grouped.add(i.id);
    const live = liveSession(root, seen.sessions, seen.boot);
    if (closed(root) || (!live && !under.some(inFlight))) continue;
    const p = panel("feature", root, under, seen);
    p.orchestrator = live && branch(root, live, seen);
    handToOrchestrator(p, seen);
    const resting = live?.status.state === "review_ready" || live?.status.state === "idle";
    const any = (...states: FlowState[]) => p.branches.some((b) => states.includes(b.state));
    // Between turns while its pieces move: that's its job, not a stop.
    if ((p.orchestrator?.state === "stopped" || p.orchestrator?.state === "review") && resting && any("working", "waiting", "needs")) {
      p.orchestrator = { ...p.orchestrator, state: "waiting", detail: any("working") ? "its agents are working" : "news on its pieces" };
    }
    heads.push(p);
  }
  for (const f of features(items)) {
    const nodes = f.nodes.map((n) => n.item).filter((i) => !grouped.has(i.id));
    // One under way is an item on its own: the chain adds nothing to it.
    if (nodes.filter(inFlight).length < 2) continue;
    for (const i of nodes) grouped.add(i.id);
    heads.push(panel("chain", nodes[0], nodes, seen));
  }
  heads.sort((a, b) => work(a.root, b.root));
  const singles = items.filter((i) => !grouped.has(i.id) && inFlight(i)).sort(work);
  return [...heads, ...singles.map((i) => panel("single", i, [i], seen))];
}

/** Whether `item` is under way and Flow draws it: not a piece of a closed feature. */
export const inFlow = (item: Item, seen: Seen): boolean =>
  inFlight(item) && flow(seen).some((p) => (p.kind === "feature" && p.root.id === item.id) || p.branches.some((b) => b.item.id === item.id));

/** How long a resting orchestrator has to pick up what a piece left before it's the
 * user's: past the five minutes a question of its own holds its news back. */
const TAKES_MS = 6 * 60_000;

/** Whether what a piece's agent left is for the feature's orchestrator to pick up, not
 * the user (#427, #574): while its turn runs, or for `TAKES_MS` after either stopped.
 * Not what it handed over in its wrap-up, nor a dialog, nor a piece the user keeps (#572). A review of its pull request that just settled is left for it too (#571). */
function led(b: Branch, review: PieceReview | undefined, lead: SessionInfo, now: number): boolean {
  if (kept(b.item) || b.session?.id === lead.id || b.session?.status.state === "needs_input") return false;
  const pr = prNumber(b.item.pr ?? "");
  const named = (n: number) => (lead.wrap?.you ?? []).some((y) => new RegExp(`#${n}(?!\\d)`).test(y));
  if (named(b.item.number ?? b.item.id) || (pr !== null && named(pr))) return false;
  const { state, since_ms } = lead.status;
  if (state === "working") return true;
  return (state === "review_ready" || state === "idle") && now - Math.max(b.session?.status.since_ms ?? 0, review?.since_ms ?? 0, since_ms) < TAKES_MS;
}

/** A piece that stopped or asks for something waits on the orchestrator while it's `led`. */
function handToOrchestrator(p: Panel, seen: Seen) {
  const lead = p.orchestrator?.session;
  if (!lead) return;
  p.branches = p.branches.map((b) =>
    (b.state === "needs" || b.state === "stopped" || b.state === "review") && led(b, reviewOf(b.item, seen), lead, seen.now) ? { ...b, state: "waiting", detail: "the feature orchestrator" } : b,
  );
}

function panel(kind: Panel["kind"], root: Item, items: Item[], seen: Seen): Panel {
  const going = items.filter(inFlight).sort((a, b) => a.id - b.id);
  const shipped = items
    .filter((i) => i.status === "shipped")
    .sort((a, b) => b.updated - a.updated || b.id - a.id)
    .slice(0, FINISHED_DRAWN);
  return {
    kind,
    root,
    orchestrator: null,
    branches: [...going, ...shipped].map((i) => branch(i, liveSession(i, seen.sessions, seen.boot), seen)),
    finished: items.filter(closed).length - shipped.length,
    unstarted: items.filter((i) => !closed(i) && !inFlight(i)).sort(order(seen.items)),
  };
}

/** Where a piece nobody has started stands: "Next", "Yours", "After #402", "To accept". */
export function aheadWord(i: Item, items: Item[]): string {
  if (i.status === "proposed") return "To accept";
  const waits = waitingOn(i, items);
  const after = waits.map((id) => refFrom(i, id, items)).join(", ");
  if (kept(i)) return after ? `Yours, after ${after}` : "Yours";
  return after ? `After ${after}` : "Next";
}

const joinedAt = (i: Item, session: number) => i.joined?.find(([s]) => s === session)?.[1] ?? 0;

/** Whether `session` is on `item` now, rather than gone on to one it joined later. */
export const stillOn = (item: Item, session: number, seen: Seen) =>
  !seen.items.some(
    (i) =>
      i.id !== item.id &&
      i.boot === seen.boot &&
      i.parent !== item.id &&
      (i.sessions ?? []).includes(session) &&
      joinedAt(i, session) > joinedAt(item, session),
  );

/** The review of `item`'s pull request (#571), as last heard. */
const reviewOf = (item: Item, seen: Seen) => seen.prs.find((p) => p.url === item.pr)?.review ?? undefined;

/** The open pull requests in `project` nobody is asked to merge yet, whatever their
 * review says (#592): their checks are running, or the poll hasn't read them since an
 * item recorded them. One it can't read is no reason to wait: that may never end. */
function unchecked(project: Item["project"], { items, prs }: Seen): string[] {
  const running = prs.filter((p) => p.project === project && p.state === "pending").map((p) => p.url);
  const recorded = items.flatMap((i) => (i.project === project && i.pr && !closed(i) && !i.pr_merged && !i.pr_closed ? [i.pr] : []));
  return [...running, ...recorded.filter((url) => !prs.some((p) => p.url === url))];
}

/** What the merge of `p` waits for beside its checks: the review of a feature's piece,
 * then what GitHub itself refuses it for, a draft or a required review not given (#816).
 * Null when you can be asked for it. */
function heldBy({ url, review, approval }: WatchedPr): string | null {
  if (review?.holds) return review.note;
  const name = prName(url);
  if (approval?.state === "draft") return `${name} to leave draft`;
  if (!approval?.required) return null;
  if (approval.state === "changes_requested") return `changes requested on ${name}`;
  if (approval.state !== "waiting") return null;
  return approval.from?.length ? `review of ${name} from ${approval.from.join(", ")}` : `review of ${name}`;
}

/** Whether `text` asks you for a merge that waits on a review or on checks: every pull
 * request it names is held, or it names none and the item's own is. */
function mergeWaits(text: string, item: Item, seen: Seen): boolean {
  if (!/^\s*merge/i.test(text)) return false;
  const reviewed = seen.prs.filter((p) => p.project === item.project && heldBy(p)).map((p) => p.url);
  const held = [...reviewed, ...unchecked(item.project, seen)].map(prNumber);
  const named = [...text.matchAll(/#(\d+)/g)].map((m) => Number(m[1]));
  const own = prNumber(item.pr ?? "");
  return named.length ? named.every((n) => held.includes(n)) : own !== null && held.includes(own);
}

function prNumber(url: string): number | null {
  const n = /\/pull\/(\d+)\/*$/.exec(url)?.[1];
  return n ? Number(n) : null;
}

/** `PR #523` from its URL. */
function prName(url: string): string {
  const n = prNumber(url);
  return n !== null ? `PR #${n}` : "the PR";
}

const CLOSED = "PR closed without merging";

/** Where one item stands, for the lists that show it on its own: Backlog and Features
 * say the state Flow does (#688). Null when it isn't under way. They don't read pull
 * requests' checks: an open one says so, and Flow says whose move it is. */
export function stands(item: Item, items: Item[], sessions: SessionInfo[], boot: number, flags: Map<number, string>): Stands | null {
  if (!inFlight(item)) return null;
  const { state, session } = branch(item, liveSession(item, sessions, boot), { items, sessions, boot, flags, prs: [], now: 0 });
  return { state, flag: state === "blocked" && session ? flags.get(session.id) : undefined };
}

/** Whether the agent on `item` stopped to ask you something before building it, to
 * approve its plan, say: yours to answer, with nothing to review yet (#753). A flag on
 * it doesn't change that. */
export function asksAtDesign(item: Item, items: Item[], sessions: SessionInfo[], boot: number): boolean {
  if (!inFlight(item)) return false;
  const { stage, state } = branch(item, liveSession(item, sessions, boot), { items, sessions, boot, flags: new Map(), prs: [], now: 0 });
  return stage === DESIGN && state === "needs";
}

/** Where an item in a session's work stands: the board's own words and colors (#578). */
export function workState(item: Item, items: Item[], sessions: SessionInfo[], boot: number, flags: Map<number, string>): ReturnType<typeof rowState> {
  const at = lane(item, sessions, boot, items);
  return rowState(item, at === "backlog" && item.status === "proposed" ? "proposed" : at, items, stands(item, items, sessions, boot, flags), (id) => refFrom(item, id, items));
}

/** The supervisor's flags in a queue, by session. */
export const flagsIn = (queue: QueueItem[]) => new Map(queue.flatMap((q) => (q.flag ? [[q.session, q.flag.reason] as const] : [])));

export function branch(item: Item, live: SessionInfo | null, seen: Seen): Branch {
  const made = (stage: number, state: FlowState, detail: string, since: number | null = null): Branch => ({
    item,
    session: live,
    stage,
    state,
    detail,
    since,
  });
  // Merged and not shipped yet is yours, as Needs you has it, while the agent that did
  // it rests on it. With pieces open it ships after them, by itself.
  const toShip = (): Branch | null => {
    if (!live || closed(item) || !stillOn(item, live.id, seen) || midTurn(live, false, seen) || movedOn(item, live, seen)) return null;
    if (seen.items.some((i) => i.parent === item.id && i.id !== item.id && !closed(i))) return null;
    return made(DONE, "needs", `ship #${item.number ?? item.id}`, live.status.since_ms);
  };
  if (closed(item) || item.pr_merged) {
    const ship = toShip();
    if (ship) return ship;
    const word = item.status === "shipped" ? "Shipped" : item.status === "dropped" ? "Dropped" : "Merged";
    return made(DONE, "done", word, item.updated * 1000);
  }
  const on = live && stillOn(item, live.id, seen) ? live : null;
  const openPr = item.pr && !item.pr_closed ? item.pr : null;
  // A wrap-up from before it joined this item is about another one.
  const wrap = on?.wrap && (on.wrap.at_ms ?? 0) >= joinedAt(item, on.id) * 1000 ? on.wrap : null;
  const work = on?.work ?? null;
  // The checked stage, then the PR, are facts; the wrap-up is what it said.
  const stage = work?.stage ? FOLD[work.stage] : openPr ? PR_OPEN : wrap?.stage ? FOLD[wrap.stage] : BUILDING;
  if (stage === DONE) return toShip() ?? made(DONE, "done", "Merged");
  const review = reviewOf(item, seen);
  const ofPr = (): [FlowState, string] | null => {
    if (!openPr) return null;
    const name = prName(openPr);
    const p = seen.prs.find((p) => p.url === openPr);
    switch (p?.state) {
      case "red":
      case "conflicting":
        return ["blocked", p.detail];
      case "pending":
        return ["waiting", `checks on ${name}`];
      case "green": {
        const held = heldBy(p);
        if (held) return ["waiting", held];
        return ["needs", review ? `merge ${name} (${review.note})` : `merge ${name}`];
      }
      default:
        return ["waiting", `${name} open`];
    }
  };
  if (!on) {
    const [state, detail] = ofPr() ?? (item.pr_closed ? ["stopped", CLOSED] : item.stopped ? ["stopped", item.stopped] : ["review", "no agent on it"]);
    return made(stage, state, detail);
  }
  const say = (state: FlowState, detail: string) => made(stage, state, detail, on.status.since_ms);
  const now = midTurn(on, wrap?.stage === "verifying", seen);
  if (now) return say(...now);
  const asks = work?.you?.length ? work.you : wrap && !wrap.was ? wrap.you : undefined;
  const you = asks?.find((y) => !mergeWaits(y, item, seen));
  if (you && work?.side === "asked_you") return say("needs", you);
  const pr = ofPr();
  if (pr?.[0] === "blocked") return say(...pr);
  if (you) return say("needs", you);
  if (pr) return say(...pr);
  if (work?.side === "stalled") return say("stopped", work.line.replace(/^(stalled: )+/, ""));
  return item.pr_closed ? say("stopped", CLOSED) : say("review", "its turn ended");
}

/** What a session's own state says, whatever it works on; null once its turn ended. */
export function midTurn({ id, status, report }: SessionInfo, checking: boolean, seen: Seen): [FlowState, string] | null {
  const summary = status.summary ?? "";
  if (status.state === "needs_input") return ["needs", summary || "answer its question"];
  // What's stuck comes first, a turn running or not: only a dialog is before it.
  const flag = seen.flags.get(id);
  if (flag) return ["blocked", flag];
  switch (status.state) {
    case "working":
      return ["working", report ?? (checking ? "verifying" : "")];
    case "blocked":
      return ["blocked", summary];
    case "paused":
      return ["waiting", "rate limit to reset"];
    case "stale":
      return ["stopped", "no output"];
    case "interrupted":
      return ["stopped", "interrupted"];
    default:
      return null;
  }
}

/** The words under a branch's circle: "Running 12m, tests 41/50", "You: merge PR
 * #523". `age` writes the time since a moment. */
export function flowLine(b: Pick<Branch, "state" | "detail" | "since">, age: (since: number) => string): string {
  const at = b.since === null ? "" : ` ${age(b.since)}`;
  const ago = at && `${at} ago`;
  const timed = (head: string) => (b.detail ? `${head}, ${b.detail}` : head);
  const said = (word: string) => (b.detail ? `${word}: ${b.detail}` : word);
  switch (b.state) {
    case "working":
      return timed(`Running${at}`);
    case "stopped":
      return timed(`Stopped${ago}`);
    case "review":
      return "To review";
    case "waiting":
      return said("Waiting");
    case "needs":
      return said("You");
    case "blocked":
      return said("Blocked");
    case "done":
      return `${b.detail}${ago}`;
  }
}

/** How many branches are in each state, in the order to say them, yours first. */
export function tally(p: Panel): { state: FlowState; text: string }[] {
  const word: [FlowState, string][] = [
    ["needs", "needs you"],
    ["blocked", "blocked"],
    ["stopped", "stopped"],
    ["review", "to review"],
    ["waiting", "waiting"],
    ["working", "running"],
  ];
  return word.flatMap(([state, w]) => {
    const n = p.branches.filter((b) => b.state === state).length;
    return n ? [{ state, text: `${n} ${state === "needs" && n > 1 ? "need you" : w}` }] : [];
  });
}

/** What it does with a piece the user keeps, and what keeping it costs (#571, #572). */
export const KEPT_DOES = "Leaves it to you. Its PR gets no separate review";

/** What an orchestrator started now does first with a piece under way: what its
 * brief asks of it (`DRIVE` in crates/valkyrie-context/src/backlog.rs). */
export function handover(b: Branch): string {
  if (kept(b.item) && b.state !== "done") return KEPT_DOES;
  switch (b.state) {
    case "working":
      return "Leaves its agent to work";
    case "waiting":
      return "Watches it, and tells you when it's yours";
    case "needs":
      return "Answers its agent, or brings it to you";
    case "blocked":
    case "stopped":
      return b.session ? "Prompts its agent to carry on" : "Starts an agent on it again";
    case "review":
      return "Reads what its agent left, then carries it on or brings it to you";
    case "done":
      return "Nothing left to do";
  }
}

/** And with one nobody has started. */
export function handoverUnstarted(i: Item, items: Item[]): string {
  if (i.status === "proposed") return "Waits for you to accept it";
  if (kept(i)) return KEPT_DOES;
  const waits = waitingOn(i, items);
  return waits.length ? `Starts an agent after ${waits.map((id) => refFrom(i, id, items)).join(", ")}` : "Starts an agent on it";
}
