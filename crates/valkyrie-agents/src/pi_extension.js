// Valkyrie's pi extension (backlog #389), written by the daemon and loaded with
// `pi -e` in every pi session it starts. It reports pi's lifecycle to `valk hook
// pi`, in the payload shape Claude Code's hooks use, so the daemon's queue,
// merge guard and activity read pi as they read Claude. Outside a Valkyrie
// session (no VALK_SESSION) it does nothing.
//
// Contract, as for the other agents' hooks: never throw into pi, never print,
// and never hold pi up longer than a hook would (HOOK_MS).
import { spawn } from "node:child_process";

const VALK = __VALK_EXE__;
const HOOK_MS = 5000;
// The tools whose file a decision's scope is matched against, as `toolName`
// names them.
const FILE_TOOLS = ["Read", "Edit", "Write"];

export default function (pi) {
  if (!process.env.VALK_SESSION) return;

  // One hook at a time, in order: two racing processes could land a tool's end
  // before its start.
  let queue = Promise.resolve();
  const run = (args, payload) =>
    (queue = queue.then(() => call(args, payload)).catch(() => ""));
  const hook = (ctx, event, extra) =>
    run(["hook", "pi"], { ...base(ctx), hook_event_name: event, ...extra });
  // The project's decisions for an event, as `valk context-hook` gives them.
  const context = (ctx, payload) =>
    run(["context-hook", "pi"], { ...base(ctx), ...payload }).then(
      (out) => field(out, "additionalContext") || "",
    );

  let primed = false;
  // A call's input, from its `tool_call` to its `tool_execution_end`, which
  // carries none.
  const inputs = new Map();

  pi.on("session_start", (event, ctx) => {
    primed = false;
    hook(ctx, "SessionStart", { source: event.reason });
  });

  pi.on("session_shutdown", (event, ctx) => {
    // `/new`, `/resume` and `/fork` start another session right after.
    if (event.reason === "quit") return hook(ctx, "SessionEnd", {});
  });

  pi.on("before_agent_start", async (event, ctx) => {
    if (event.messageType !== "user") return;
    const prompt = event.prompt ?? "";
    hook(ctx, "UserPromptSubmit", { prompt });
    // What Claude gets (backlog #460): the session's start with its first
    // prompt, then with each prompt the decisions it bears on. In that order,
    // so a prompt isn't handed again what the start already gave.
    const parts = [];
    if (!primed) {
      primed = true;
      parts.push(await context(ctx, { hook_event_name: "SessionStart" }));
    }
    parts.push(await context(ctx, { hook_event_name: "UserPromptSubmit", prompt }));
    const text = parts.filter(Boolean).join("\n\n");
    if (text) return { message: { customType: "valkyrie", content: text, display: false } };
  });

  pi.on("tool_call", async (event, ctx) => {
    const payload = {
      tool_name: toolName(event.toolName),
      tool_input: toolInput(event),
      tool_use_id: event.toolCallId,
    };
    inputs.set(event.toolCallId, payload.tool_input);
    if (event.parentToolCallId) payload.agent_id = event.parentToolCallId;
    // The decisions scoped to a file pi opens, the first time (backlog #460),
    // read before its next model call as Claude reads them. The call doesn't
    // wait on them.
    if (FILE_TOOLS.includes(payload.tool_name))
      context(ctx, { hook_event_name: "PreToolUse", ...payload }).then((text) => {
        if (!text) return;
        try {
          pi.sendMessage({ customType: "valkyrie", content: text, display: false }, { deliverAs: "steer" });
        } catch {}
      });
    if (payload.tool_name !== "Bash") return void hook(ctx, "PreToolUse", payload);
    // The merge guard (ADR-0015) answers a shell call before it runs.
    const out = await hook(ctx, "PreToolUse", payload);
    if (field(out, "permissionDecision") === "deny")
      return { block: true, reason: field(out, "permissionDecisionReason") };
  });

  pi.on("tool_execution_end", (event, ctx) => {
    const payload = {
      tool_name: toolName(event.toolName),
      tool_input: inputs.get(event.toolCallId) ?? {},
      tool_use_id: event.toolCallId,
    };
    inputs.delete(event.toolCallId);
    if (event.parentToolCallId) payload.agent_id = event.parentToolCallId;
    // What went wrong, for `valk sessions search` to pair with what worked next.
    if (event.isError) payload.error = resultText(event.result);
    // A second look (the ghost pair, backlog #432) comes back here, as Claude's
    // does: pi reads it before its next model call.
    hook(ctx, event.isError ? "PostToolUseFailure" : "PostToolUse", payload).then((out) => {
      const look = field(out, "additionalContext");
      if (typeof look !== "string" || !look) return;
      try {
        pi.sendMessage({ customType: "valkyrie", content: look, display: true }, { deliverAs: "steer" });
      } catch {}
    });
  });

  // A Claude plan's windows, in each model response's headers (backlog #446):
  // Valkyrie's quota reading, as Claude Code's status line gives it. Sent when
  // it says something new, or a minute on.
  let quota = { said: "", at: 0 };
  pi.on("after_provider_response", (event, ctx) => {
    const headers = {};
    for (const [name, value] of Object.entries(event?.headers ?? {}))
      if (/^anthropic-ratelimit-unified-(5h|7d)-(utilization|reset)$/i.test(name))
        headers[name.toLowerCase()] = String(value);
    const said = JSON.stringify(headers);
    if (said === "{}") return;
    const now = Date.now();
    if (said === quota.said && now - quota.at < 60000) return;
    quota = { said, at: now };
    hook(ctx, "Quota", { headers });
  });

  pi.on("ui_prompt_start", (event, ctx) => {
    hook(ctx, "UiPromptStart", { kind: event.kind, title: event.title ?? "" });
  });

  pi.on("ui_prompt_end", (_event, ctx) => {
    hook(ctx, "UiPromptEnd", { idle: ctx.isIdle() });
  });

  // Whether this run's Stop went out at `agent_before_settle` already, and
  // whether Valkyrie kept the run going there (Claude's `stop_hook_active`).
  let stopped = false;
  let kept = false;

  // The last point a run can still go on: Valkyrie's Stop policies and its
  // wrap-up nudge (ADR-0013) answer here, as a block from Claude's Stop hook
  // does, by adding their reason and asking pi to continue (backlog #429).
  pi.on("agent_before_settle", async (event, ctx) => {
    const payload = stop(ctx, false);
    // A failed turn is never kept going; `agent_settled` tells of it.
    if (payload.error) return;
    payload.stop_hook_active = kept;
    const reason = field(await hook(ctx, "Stop", payload), "reason");
    if (typeof reason !== "string" || !reason) {
      stopped = true;
      return;
    }
    kept = true;
    const entries = Array.isArray(event.entries) ? event.entries : [];
    return {
      entries: [...entries, { type: "custom_message", customType: "valkyrie", content: reason, display: true }],
      continue: true,
    };
  });

  pi.on("agent_settled", (event, ctx) => {
    const aborted = event.aborted === true;
    // An abort skips `agent_before_settle`, or comes after it: told here.
    const told = stopped && !aborted;
    stopped = false;
    kept = false;
    if (!told) hook(ctx, "Stop", stop(ctx, aborted));
  });
}

// A Stop hook's payload for the run that is ending.
function stop(ctx, aborted) {
  const last = lastAssistant(ctx);
  const extra = { aborted, last_assistant_message: text(last) };
  if (last?.stopReason === "error") extra.error = last.errorMessage ?? "error";
  return extra;
}

function base(ctx) {
  let session_id;
  let transcript_path;
  try {
    session_id = ctx.sessionManager.getSessionId();
    // The session file, for the web app's Chat tab (backlog #430); none with
    // `--no-session`.
    transcript_path = ctx.sessionManager.getSessionFile() ?? undefined;
  } catch {}
  return { session_id, transcript_path, cwd: ctx.cwd };
}

// A tool result's text, cut short: what a failure said.
function resultText(result) {
  const content = result?.content ?? result;
  const out = typeof content === "string" ? content : text({ content });
  return out.length > 2000 ? out.slice(0, 2000) : out;
}

// pi's tools under Claude's names, so the daemon's tool rules apply as they are.
function toolName(name) {
  const known = { bash: "Bash", edit: "Edit", write: "Write", read: "Read", powershell: "PowerShell" };
  return known[name] ?? name;
}

function toolInput(event) {
  const input = event.input ?? {};
  switch (event.toolName) {
    case "bash":
    case "powershell":
      return { command: input.command };
    case "edit":
    case "write":
    case "read":
      return { file_path: input.path };
    default:
      return {};
  }
}

function lastAssistant(ctx) {
  try {
    const branch = ctx.sessionManager.getBranch();
    for (let i = branch.length - 1; i >= 0; i--) {
      const m = branch[i]?.message;
      if (branch[i]?.type === "message" && m?.role === "assistant") return m;
    }
  } catch {}
  return undefined;
}

function text(message) {
  const content = message?.content;
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .filter((c) => c?.type === "text")
    .map((c) => c.text)
    .join("\n");
}

// A field of the hook's JSON answer, wherever it nests: the last line that
// has it, since a hook may print more than one answer.
function field(out, name) {
  let found;
  for (const line of String(out ?? "").split("\n")) {
    try {
      const doc = JSON.parse(line);
      const value = doc?.hookSpecificOutput?.[name] ?? doc?.[name];
      if (value !== undefined) found = value;
    } catch {}
  }
  return found;
}

function call(args, payload) {
  return new Promise((resolve) => {
    let out = "";
    let child;
    try {
      child = spawn(VALK, args, { stdio: ["pipe", "pipe", "ignore"] });
    } catch {
      return resolve("");
    }
    const timer = setTimeout(() => child.kill(), HOOK_MS);
    child.on("error", () => {
      clearTimeout(timer);
      resolve("");
    });
    child.stdout.on("data", (d) => (out += d));
    child.on("close", () => {
      clearTimeout(timer);
      resolve(out.trim());
    });
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(payload));
  });
}
