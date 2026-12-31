// Draws the web app's desktop pictures for the README: docs/images/web-*.png. A
// stand-in daemon answers the built app with one made-up project, a web shop with a
// guest checkout under way, so every picture tells the same story:
//
//     cd web && npm run build
//     npm i --no-save playwright && npx playwright install chromium
//     node ../docs/demo/desktop.mjs ../docs/images            # all of them
//     node ../docs/demo/desktop.mjs ../docs/images flow chat  # only these
//
// CHROMIUM uses a browser of your own. Needs ImageMagick's `magick`.

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { ORIGIN, appContext, launch, round } from "./harness.mjs";

const outDir = resolve(process.argv[2] ?? "docs/images");
const only = process.argv.slice(3);
const W = 1200;
const H = 760;
/** For the pages that are one column: shown two to a row in the README. */
const SMALL = [800, 640];

const now = Date.now();
const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const secs = (ms) => Math.floor(ms / 1000);
const SHOP = "/home/you/repos/shop";
const API = "/home/you/repos/api";
const pull = (n, repo = "shop") => `https://github.com/you/${repo}/pull/${n}`;

// ---- Sessions ----

const session = (id, name, state, more = {}) => {
  const { agent = "claude", ask = null, summary = null, ago = 5 * MIN, cwd = SHOP, ...rest } = more;
  return {
    id,
    name,
    command: [agent],
    cwd,
    pid: 1000 + id,
    created_unix: secs(now - 3 * HOUR),
    title: null,
    clients: 0,
    exited: null,
    last_input_ms: 0,
    status: { agent, state, ask, summary, since_ms: now - ago, seq: 3, seen: false, hooked: true },
    chat: `/home/you/.claude/projects/${id}.jsonl`,
    ...rest,
  };
};
const work = (line, more = {}) => ({ line, you: [], marks: [], ...more });

const SESSIONS = [
  session(1, "guest-checkout", "working", {
    ago: 2 * MIN, stand: "working", summary: "Checking PR #88 against its Done when list",
    wrap: { stage: "building", done: "PR #88 checked", left: [], you: ["merge PR #88"], at_ms: now - 6 * MIN },
  }),
  session(2, "guest-cart", "working", { ago: 12 * MIN, stand: "working", report: "tests 41/50", board: 1, started_by: 1, summary: "Merging the two carts" }),
  session(3, "guest-emails", "review_ready", {
    ago: 6 * MIN, stand: "needs_you", board: 2, started_by: 1,
    summary: "Order email for guests",
    wrap: { stage: "in_pr", done: "guests get an order email", left: [], you: ["merge PR #88"], at_ms: now - 6 * MIN },
    work: work("you: merge PR #88 · guests get an order email", { stage: "in_pr", you: ["merge PR #88"] }),
  }),
  session(4, "pay-as-guest", "needs_input", { ago: 40_000, ask: "permission", stand: "needs_you", board: 3, started_by: 1, summary: "Bash: pnpm test:payments" }),
  session(5, "search-speed", "working", { agent: "codex", ago: 4 * MIN, stand: "working", board: 4, summary: "Adding an index on product names" }),
  session(6, "price-rounding", "blocked", { ago: 9 * MIN, stand: "blocked", summary: "conflicts with search-speed on src/catalog/price.ts" }),
  session(7, "rate-limit", "working", { agent: "pi", cwd: API, ago: 7 * MIN, stand: "working", summary: "Counting failed logins per address" }),
  session(20, "Which database for a side project?", "review_ready", { kind: "chat", cwd: "/home/you/assistant", ago: 3 * MIN, summary: "SQLite, until you need a second writer" }),
];
const by = (id) => SESSIONS.find((s) => s.id === id);

const CONFLICT = {
  reason: "conflicts with search-speed on src/catalog/price.ts",
  pr: pull(90),
  seq: 3,
  step: { action: "reassign", alt: "combine", why: "three turns in, the two still change the same lines" },
  conflict: {
    file: "src/catalog/price.ts",
    owner: 5,
    sides: [
      { session: 5, name: "search-speed", branch: "fix/31-search", lines: "line 18", text: "cached(cents/100)" },
      { session: 6, name: "price-rounding", branch: "fix/32-rounding", lines: "line 18", text: "round(cents)/100" },
    ],
  },
};
const queued = (id, more = {}) => {
  const s = by(id);
  return { session: id, name: s.name, cwd: s.cwd, status: s.status, wrap: s.wrap, work: s.work, ...more };
};
const MERGE = { kind: "merge", text: "merge PR #88", what: "Email guests their order", door: { to: "pr", url: pull(88) }, from: ["k3"], last_ms: now - 6 * MIN, holds: 1 };
const QUEUE = [queued(4, { holds: 0 }), queued(6, { flag: CONFLICT })];

const PROMPT = [
  "● The card form works without an account. Running the payment tests.",
  "─".repeat(78),
  " Bash command",
  "",
  "   pnpm test:payments",
  "   Run the payment tests against the sandbox",
  "",
  " Do you want to proceed?",
  " ❯ 1. Yes",
  "   2. Yes, and don't ask again for pnpm test:payments",
  "   3. No, and tell Claude what to do differently (esc)",
  "",
  " Esc to cancel · Tab to amend",
].join("\n");

// ---- The backlog ----

const item = (id, title, kind, more = {}) => ({
  id,
  number: id,
  title,
  body: "",
  kind,
  status: "open",
  priority: "p2",
  project: SHOP,
  by: "human",
  boot: 1,
  created: secs(now - DAY - id * 10 * MIN),
  updated: secs(now - id * MIN),
  ...more,
});
const INTENT = {
  why: "One in three carts is left at the sign-in page.",
  see: "After paying, a guest gets an email with a link to their order. No account needed to open it.",
  done_when: ["the link opens the order without signing in", "the link stops working after 30 days", "a wrong link says so, and shows nothing"],
  not_doing: ["changing or cancelling an order from the link"],
  by: "claude",
  boot: 1,
  at: secs(now - 2 * HOUR),
};
const ITEMS = [
  item(20, "Guest checkout", "feature", { sessions: [1], priority: "p1" }),
  item(21, "Address form without an account", "feature", { parent: 20, status: "shipped", pr: pull(84) }),
  item(22, "Keep a guest's cart when they sign in", "feature", { parent: 20, sessions: [2], branch: "feat/22-guest-cart" }),
  item(23, "Email guests their order", "feature", { parent: 20, sessions: [3], branch: "feat/23-guest-emails", pr: pull(88) }),
  item(24, "Pay without an account", "feature", { parent: 20, sessions: [4], branch: "feat/24-pay-as-guest" }),
  item(25, "Track an order from its link", "feature", {
    parent: 20, blocked_by: [23], intent: INTENT,
    body: "Guests can't see their order once they close the tab. Give them a link.",
    steps: {
      count: 1,
      stands: [{ kind: "mockup", state: "reported", step: 1, at: secs(now - 8 * MIN), by: "claude" }],
      mockup: { step: 1, at: secs(now - 8 * MIN), by: "claude", state: "waiting" },
    },
  }),
  item(31, "Search is slow with two filters on", "bug", { sessions: [5], branch: "fix/31-search", priority: "p1" }),
  item(32, "Prices are off by a cent", "bug", { sessions: [6], branch: "fix/32-rounding", pr: pull(90) }),
  item(33, "Export orders as CSV", "feature", { priority: "p1" }),
  item(34, "Dark mode flashes white on load", "bug"),
  item(35, "Split the checkout reducer", "debt"),
  item(36, "The coupon box takes expired codes", "bug", { status: "proposed", by: "claude" }),
  item(37, "Upgrade to React 19", "chore", { status: "shipped", pr: pull(81) }),
  item(38, "Product images load twice", "bug", { status: "shipped", pr: pull(83) }),
  item(8, "Rate-limit the login endpoint", "bug", { project: API, sessions: [7], branch: "fix/8-rate-limit" }),
];
const LAUNCHES = [
  { id: 1, project: SHOP, item: 33, number: 33, title: "Export orders as CSV", agent: "claude", why: "nothing blocks it, and shop has room for another agent", made: secs(now - 2 * MIN) },
];
const MOCKUP_STEP = {
  id: 1, kind: "mockup", by: "claude", at: secs(now - 8 * MIN), outcome: "done", note: "",
  proof: [{ is: "image", name: "1-1.png", label: "desktop" }],
};

// ---- Pull requests ----

const watched = (n, project, itemId, state, detail, more = {}) => ({ url: pull(n), project, item: itemId, state, detail, read_at: secs(now - MIN), ...more });
const PRS = [
  watched(88, SHOP, 23, "green", "CI green", { order: 1 }),
  watched(90, SHOP, 32, "green", "CI green", { order: 2, merge_note: "merge after #88: conflicts on src/catalog/price.ts" }),
];
const HEAD = "9d03fa1";
const step = (id, kind, proof, proves) => ({ id, kind, by: "claude", at: secs(now - 7 * MIN), commit: HEAD, outcome: "done", note: "", proof, proves });
const PR_REVIEW = {
  url: pull(88),
  title: "Email guests their order",
  watched: PRS[0],
  handoff: { stage: "in_pr", done: "guests get an order email, in their language", left: [], you: ["merge PR #88"], at_ms: now - 6 * MIN },
  session: 3,
  omitted: 0,
  files: [
    {
      path: "src/orders/email.ts", status: "modified", added: 6, removed: 2, binary: false, cut: false,
      patch: [
        "@@ -12,8 +12,12 @@ export async function orderPlaced(order: Order) {",
        "   const total = money(order.total);",
        "-  if (!order.user) return;",
        "-  await send(order.user.email, orderEmail(order, total));",
        "+  // A guest has no user, but always leaves an address to write to.",
        "+  const to = order.user?.email ?? order.guest.email;",
        "+  const lang = order.user?.lang ?? order.guest.lang;",
        "+  await send(to, orderEmail(order, total, lang));",
        " }",
      ].join("\n"),
    },
  ],
  proof: {
    item: 23,
    checks: [
      { check: "a guest gets the email after paying", state: "holds", says: "tests passed", steps: [1] },
      { check: "it's in the language they shopped in", state: "holds", says: "tests passed", steps: [2] },
      { check: "a signed-in customer's email is unchanged", state: "stale", says: "tests passed, on an older commit (41c9e02, the pull request is at 9d03fa1)", steps: [3] },
    ],
    steps: [
      step(1, "tests", [{ is: "run", command: "pnpm test guest-email", exit: 0, output: "6 passed", ms: 2100 }], ["a guest gets the email after paying"]),
      step(2, "tests", [{ is: "run", command: "pnpm test email-lang", exit: 0, output: "4 passed", ms: 1700 }], ["it's in the language they shopped in"]),
      { ...step(3, "tests", [{ is: "run", command: "pnpm test email", exit: 0, output: "11 passed", ms: 2600 }], ["a signed-in customer's email is unchanged"]), commit: "41c9e02" },
    ],
  },
};

// ---- Memory ----

const decision = (id, title, kind, body, more = {}) => ({
  id, project: SHOP, title, body, kind, status: "active",
  created: secs(now - id * DAY), updated: secs(now - id * DAY),
  provenance: { by: "claude", session: "guest-checkout", cwd: SHOP },
  fresh: { confirmed: secs(now - id * DAY) },
  ...more,
});
const DECISIONS = [
  decision(3, "Money is cents, as an integer", "constraint", "Never a float. Round once, when it's shown.", { pinned: true, provenance: { by: "human" } }),
  decision(5, "Use pnpm, not npm", "decision", "The lockfile is pnpm's. npm install rewrites it."),
  decision(6, "The payment sandbox needs VPN off", "gotcha", "It times out after 30 seconds and looks like a failing test."),
  decision(9, "One form component for guests and members", "pattern", "Pass the customer in; don't fork the form.", { scope: ["src/checkout/**"] }),
  decision(12, "Emails go through the queue", "decision", "Sending inside the request lost orders when the mail server was slow.", { scope: ["src/orders/**"] }),
  decision(14, "Run the search tests one at a time", "fix", "They share an index.", { scope: ["tests/search/**"] }),
];
const PROPOSALS = [
  decision(15, "Don't add a date library", "decision", "Intl does what the shop needs.\n\nFrom your message: “no moment, no dayjs. we just use Intl for dates”", {
    status: "proposed", created: secs(now - 4 * MIN), updated: secs(now - 4 * MIN), provenance: { by: "valkyrie", session: "guest-emails", cwd: SHOP },
  }),
];

// ---- History, jobs, chat ----

const entry = (key, what, more = {}) => ({
  key, repo: "shop", cwd: SHOP, agent: "claude", what, outcome: "done", detail: "", prompts: 3,
  first_ms: now - 3 * HOUR, last_ms: now - 20 * MIN, lane: "finished", ...more,
});
const ENTRIES = [
  entry("k2", "#22 Keep a guest's cart when they sign in", { session: 2, item: 22, outcome: "working", lane: "in_flight", work: work("tests 41/50"), last_ms: now - MIN }),
  entry("k7", "#8 Rate-limit the login endpoint", { session: 7, repo: "api", cwd: API, agent: "pi", item: 8, outcome: "working", lane: "in_flight", work: work("counting failed logins per address"), last_ms: now - 2 * MIN }),
  entry("k5", "#31 Search is slow with two filters on", { session: 5, agent: "codex", item: 31, lane: "waiting_on_ci", outcome: "waiting", work: work("PR #91 pushed, waiting on CI"), last_ms: now - 4 * MIN }),
  entry("k3", "#23 Email guests their order", { session: 3, item: 23, pr: pull(88), work: work("guests get an order email"), last_ms: now - 6 * MIN }),
  entry("k8", "#38 Product images load twice", { item: 38, pr: pull(83), outcome: "shipped", detail: "PR #83 merged", work: work("PR #83 merged · one request per image"), last_ms: now - 50 * MIN }),
];
const MOVES = [
  { kind: "answer", text: "answer pay-as-guest: run the payment tests?", what: "#24 Pay without an account", door: { to: "session", id: 4 }, from: ["k4"], last_ms: now - 40_000 },
  MERGE,
  { kind: "approve", text: "approve the mockup for #25", what: "Track an order from its link", door: { to: "item", id: 25 }, from: ["k1"], last_ms: now - 8 * MIN },
];

/** The next `hour:min` after now, or the last one before it; `weekdays` skips the weekend. */
const clock = (hour, min, step, weekdays = false) => {
  const d = new Date(now);
  d.setHours(hour, min, 0, 0);
  while ((d - now) * step <= 0 || (weekdays && [0, 6].includes(d.getDay()))) d.setDate(d.getDate() + step);
  return d.getTime();
};
const agentJob = (name, cron, prompt, next, more = {}) => ({
  job: { name, cron, folder: SHOP, push: "on_failure", run: { kind: "agent", agent: "claude", model: "sonnet", prompt, env: "inherit" } },
  next_ms: next,
  last: { id: 1, job: name, trigger: "schedule", started_ms: now - 5 * HOUR, ended_ms: now - 5 * HOUR + 4 * MIN, ok: true },
  ...more,
});
const JOBS = [
  agentJob("morning-triage", "0 7 * * 1-5", "Read last night's errors and file what's new.", clock(7, 0, 1, true)),
  agentJob("flaky-tests", "0 2 * * *", "Find the tests that failed and then passed this week.", clock(2, 0, 1)),
  agentJob("dependency-check", "@weekly", "List updates worth taking, and what they'd break.", now + 3 * DAY),
  {
    job: { name: "backup-db", cron: "30 3 * * *", folder: API, push: "on_failure", run: { kind: "command", argv: ["./scripts/backup.sh"], env: "inherit" } },
    next_ms: clock(3, 30, 1),
    last: { id: 2, job: "backup-db", trigger: "schedule", started_ms: now - 14 * HOUR, ended_ms: now - 14 * HOUR + MIN, ok: true },
  },
];

const tool = (id, name, summary, detail, status = "ok") => ({ k: "tool", id, tool: name, summary, status, detail });
const user = (id, text) => ({ k: "user", id, text });
const say = (id, text) => ({ k: "say", id, text });
const CHATS = {
  2: [
    say("s1", "A guest's cart now moves to their account when they sign in. If both have the same product, I keep the larger amount."),
    tool("t1", "Edit", "src/cart/merge.ts", { file: "src/cart/merge.ts", diff: "+export function merge(guest: Cart, saved: Cart) {" }),
    tool("t2", "Bash", "pnpm test cart", { command: "pnpm test cart" }, "running"),
  ],
  3: [
    say("s1", "Guests get the order email now, in the language they shopped in. **PR #88** is up and CI is green."),
    tool("t1", "Bash", "gh pr checks 88", { command: "gh pr checks 88", result: "All checks passed" }),
    say("s2", "Nothing left on this one. It's ready for you to merge."),
  ],
  4: [
    user("u1", "Start on paying without an account. Keep one card form for everyone."),
    say("s1", "Guests and members can share the form: it only needs a name, an email and an address, and a member's come filled in. I'll pass the customer in instead of reading it from the session."),
    tool("t1", "Edit", "src/checkout/CardForm.tsx", { file: "src/checkout/CardForm.tsx", diff: "-  const customer = useSession().user;\n+  const { customer } = props;" }),
    tool("t2", "Edit", "src/checkout/pay.ts", { file: "src/checkout/pay.ts", diff: "+export async function payAsGuest(guest: Guest, card: Card) {" }),
    say("s2", "The card form works without an account. I want to run the payment tests against the sandbox."),
    tool("t3", "Bash", "pnpm test:payments", { command: "pnpm test:payments" }, "running"),
  ],
  5: [
    say("s1", "Each filter scans the whole table. One index on name and category covers both, so I'm adding that."),
    tool("t1", "Write", "migrations/0031_search.sql", { file: "migrations/0031_search.sql", content: "" }),
    tool("t2", "Bash", "pnpm bench search", { command: "pnpm bench search" }, "running"),
  ],
  20: [
    user("u1", "I'm building a small habit tracker for me and two friends. Postgres or SQLite?"),
    say(
      "s1",
      "SQLite. Three people won't outgrow it, and there's no server to run or pay for.\n\n- **Backups** are copying one file.\n- **Moving later** is easy if you keep your SQL plain.\n\nI'd switch to Postgres when a second machine has to write to it.",
    ),
    user("u2", "Good. What would the tables look like?"),
    say("s2", "Two are enough to start:\n\n```sql\ncreate table habit (id integer primary key, person text, name text);\ncreate table done (habit integer references habit, day text, unique (habit, day));\n```\n\nA streak is then a query over `done`, so there's nothing to keep in sync."),
  ],
};
const pastChat = (key, what, ago) => ({ ...entry(key, what), chat: true, repo: "assistant", cwd: "/home/you/assistant", started_ms: now - ago, first_ms: now - ago, last_ms: now - ago, ended_ms: now - ago });
const PAST = [
  pastChat("c1", "Plan a week in Lisbon", DAY),
  pastChat("c2", "Why is my build twice as slow on CI?", DAY + 2 * HOUR),
  pastChat("c3", "Explain this electricity bill", 4 * DAY),
];

const RUNS = [];
for (let at = clock(7, 0, -1, true), id = 5; id > 0; id--) {
  const ok = id !== 3;
  RUNS.push({
    id, job: "morning-triage", trigger: "schedule", ok, exit: ok ? 0 : 1, why: ok ? null : "asked a question", report: id,
    started_ms: at, ended_ms: at + (2 + id) * MIN,
    usage: { input_tokens: 41_000 + id * 900, output_tokens: 2_100 + id * 40, cache_read_tokens: 0, cache_write_tokens: 0 },
  });
  const day = new Date(at);
  do day.setDate(day.getDate() - 1);
  while ([0, 6].includes(day.getDay()));
  at = day.getTime();
}
const SAID = {
  5: "1 new error, filed: #36 The coupon box takes expired codes.",
  4: "Nothing new. The two from Tuesday are still open.",
  3: "Should I file the timeouts as one bug or three?",
  2: "2 new errors, both filed: #34 and #38.",
  1: "Nothing new.",
};
const REPORTS = RUNS.map((r) => ({
  id: r.id, job: r.job, job_name: r.job, session: 40 + r.id, started: secs(r.started_ms), cwd: SHOP, agent: "claude", ok: r.ok, why: r.why,
  message: SAID[r.id],
  at_ms: r.ended_ms, read: true, push: "on_failure", place: "project",
}));

// ---- The wiki ----

const wikiPage = (slug, title, summary, scope, more = {}) => ({ slug, title, summary, scope, commit: HEAD, updated: secs(now - 2 * DAY), stale: null, body: "", ...more });
const WIKI = [
  wikiPage("overview", "Overview", "What the shop is made of, and how a request moves through it", ["src"]),
  wikiPage("checkout", "Checkout", "From cart to paid order: steps, state and what can fail", ["src/checkout"]),
  wikiPage("orders", "Orders and emails", "Order states, the mail queue and retries", ["src/orders"]),
  wikiPage("search", "Search", "The index, filters and ranking", ["src/search"], { stale: "412 lines changed since it was written" }),
  wikiPage("testing", "Testing", "Which tests need the sandbox, and how to run one", ["tests"]),
];

// ---- The daemon ----

const empty = { full: true, size: { cols: 100, rows: 30 }, rows: [], cursor: { x: 0, y: 0, visible: false }, modes: { app_cursor: false, bracketed_paste: false, alt_screen: false }, title: null };
const rows = (text) => text.split("\n").map((line, y) => ({ y, spans: line ? [{ x: 0, text: line }] : [] }));
const ANSWERS = {
  hello: { t: "hello", protocol: 99, app_protocol: 99, generation: 1, boot: 1 },
  supervisor_watch: { t: "supervisor_watch", prs: PRS, polled_at: secs(now - MIN), next_at: secs(now + 4 * MIN), on: true },
  supervisor_log: { t: "supervisor_log", entries: [], on: true },
  review_pr: { t: "pr_review", review: PR_REVIEW },
  decisions: { t: "decisions", decisions: DECISIONS },
  lessons: { t: "lessons", lessons: [] },
  decision_cards: { t: "decision_cards", cards: [] },
  served_to: { t: "served_to", sessions: [] },
  digest: { t: "digest", digest: { since_ms: now - 2 * HOUR, until_ms: now, away: true, by: "repo", entries: ENTRIES, moves: MOVES, markdown: "" } },
  history: { t: "history", sessions: PAST },
  wiki: { t: "wiki", listing: { root: SHOP, pages: WIKI } },
  repos: { t: "repos", list: { repos: [{ path: SHOP, label: "~/repos/shop", added: false }, { path: API, label: "~/repos/api", added: false }], folders: [], hidden: [] } },
  chat_settings: { t: "chat_settings", settings: { folder: "/home/you/assistant", agent: "claude", model: "sonnet", env: "inherit", idle_minutes: 15 } },
  piece_reviews: { t: "piece_reviews", on: false },
  docs: { t: "docs", docs: [], root: "/home/you/docs", unread: 0, at: secs(now) },
  pictures: { t: "pictures", pictures: [] },
  session_files: { t: "session_files", files: [], passing: [] },
};

// Two other machines, for the picture of all of them in one app.
const far = (sessions, queue = []) => (ws) => {
  const send = (m) => ws.send(JSON.stringify(m));
  ws.onMessage((raw) => {
    const m = JSON.parse(raw);
    if (m.req === undefined) return;
    send({ t: "ok", req: m.req, reply: m.t === "list" ? { t: "sessions", sessions, layouts: [] } : m.t === "hello" ? ANSWERS.hello : { t: "done" } });
    if (m.t !== "watch_queue") return;
    send({ t: "queue", items: queue, moves: [] });
    send({ t: "items", items: [], launches: [] });
  });
};
const SITE = session(1, "landing-page", "review_ready", { cwd: "/home/you/repos/site", ago: 11 * MIN, stand: "needs_you", summary: "New hero is up on the preview link. Keep it?" });
const HOSTS = {
  laptop: far([SITE, session(2, "blog-search", "working", { agent: "codex", cwd: "/home/you/repos/site", stand: "working", summary: "Indexing the posts" })], [
    { session: 1, name: SITE.name, cwd: SITE.cwd, status: SITE.status },
  ]),
  server: far([session(1, "nightly-build", "working", { agent: "copilot", cwd: "/srv/infra", ago: 21 * MIN, stand: "working", summary: "Bisecting the slow step" })]),
};

/** `few` keeps only those sessions, and nothing waiting on you. */
const daemon = ({ hosts = {}, few }) => (ws) => {
  const send = (m) => ws.send(JSON.stringify(m));
  ws.onMessage((raw) => {
    const m = JSON.parse(raw);
    const ok = (reply) => send({ t: "ok", req: m.req, reply });
    switch (m.t) {
      case "hosts":
        return ok({ t: "hosts", hosts: Object.keys(hosts) });
      case "list":
        return ok({ t: "sessions", sessions: SESSIONS.filter((s) => !few || few.includes(s.id)), layouts: [] });
      case "watch_queue":
        ok({ t: "done" });
        send({ t: "queue", items: few ? [] : QUEUE, moves: few ? [] : [MERGE] });
        // After the sessions, which say what lane each item is in.
        setTimeout(() => send({ t: "items", items: few ? ITEMS.filter((i) => i.sessions?.some((n) => few.includes(n))) : ITEMS, launches: few ? [] : LAUNCHES }), 400);
        send({ t: "jobs", jobs: JOBS, proposals: [] });
        send({ t: "reports", items: REPORTS });
        return send({ t: "proposals", items: few ? [] : PROPOSALS });
      case "dump":
        return ok({ t: "text", text: m.session === 4 ? PROMPT : "" });
      case "attach":
        ok({ t: "done" });
        return send({ t: "screen", session: m.session, update: m.session === 4 ? { ...empty, rows: rows(PROMPT) } : empty });
      case "chat":
        if (m.session != null) send({ t: "chat", session: m.session, items: CHATS[m.session] ?? [], reset: true });
        return;
      case "follow_board":
        for (const s of m.sessions) send({ t: "board_chat", session: s, items: CHATS[s] ?? [], reset: true });
        return;
      case "jobs":
        return ok(m.action.do === "history" ? { t: "job_runs", runs: RUNS } : { t: "jobs", jobs: JOBS, proposals: [] });
      case "item_steps":
        return ok({ t: "item_steps", steps: m.id === 25 ? [MOCKUP_STEP] : [], answers: [], moved: [] });
      default:
        if (ANSWERS[m.t]) return ok(ANSWERS[m.t]);
        if (m.req !== undefined) ok({ t: "done" });
    }
  });
};

// ---- The pictures ----

/** Each picture: where it is, what has to be on it before it's taken, and what to do first. */
const SHOTS = {
  home: { at: "#/s/4", wait: "I'll pass the customer in" },
  flow: { at: "#/work", wait: "Feature orchestrator", size: [1200, 880] },
  backlog: { at: "#/backlog", wait: "Export orders as CSV" },
  mockup: { at: "#/backlog/shop/25", wait: "Approve mockup", size: [1200, 900] },
  watch: { at: "#/work/watch", wait: "One index on name" },
  review: { at: "#/", wait: "Review run", click: "Review run", then: "Done when" },
  memory: { at: "#/memory", wait: "Use pnpm, not npm", size: SMALL },
  wiki: { at: "#/memory/wiki", wait: "Orders and emails", pick: "shop", size: SMALL },
  history: { at: "#/history", wait: "Your moves", size: SMALL },
  jobs: { at: "#/job/morning-triage", wait: "Read last night", size: SMALL },
  chat: { at: "#/chat/20", wait: "A streak is then a query" },
  machines: { at: "#/", wait: "nightly-build", hosts: HOSTS, few: [5, 7], size: SMALL },
};

const dir = mkdtempSync(join(tmpdir(), "valk-desktop-"));
const browser = await launch();

// The mockup an agent made for #25: a page of the shop, drawn here.
const art = await browser.newPage({ viewport: { width: 900, height: 520 } });
await art.setContent(readFileSync(new URL("mockup.html", import.meta.url), "utf8"));
const mockup = await art.screenshot();
await art.close();

const contextFor = ({ hosts = {}, few }) => appContext(browser, {
  viewport: { width: W, height: H },
  daemon: daemon({ hosts, few }),
  hosts,
  api: { "/api/step-image/25/1-1.png": { body: mockup, contentType: "image/png" }, "/api/themes": { json: [] } },
});
for (const [name, shot] of Object.entries(SHOTS)) {
  if (only.length && !only.includes(name)) continue;
  const context = await contextFor(shot);
  const page = await context.newPage();
  page.on("pageerror", (e) => console.error(`${name}: page error: ${e.message}`));
  const [width, height] = shot.size ?? [W, H];
  await page.setViewportSize({ width, height });
  await page.goto(`${ORIGIN}/${shot.at}`);
  await page.getByText(shot.wait).first().waitFor({ timeout: 8000 });
  if (shot.pick) await page.locator("select").first().selectOption({ label: shot.pick });
  if (shot.click) {
    await page.getByText(shot.click).first().click();
    await page.getByText(shot.then).first().waitFor({ timeout: 8000 });
  }
  await page.waitForTimeout(900);
  const raw = join(dir, `${name}.png`);
  await page.screenshot({ path: raw, animations: "disabled" });
  const dst = join(outDir, `web-${name}.png`);
  // 256 colors is plenty for flat UI, and a third the size.
  execFileSync("magick", [round(raw, join(dir, `${name}-r.png`), 24), "-strip", "-colors", "256", "-define", "png:compression-level=9", dst]);
  console.log(`wrote ${dst}`);
  await context.close();
}
await browser.close();
rmSync(dir, { recursive: true });
