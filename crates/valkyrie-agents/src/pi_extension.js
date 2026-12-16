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

export default function (pi) {
  if (!process.env.VALK_SESSION) return;

  // One hook at a time, in order: two racing processes could land a tool's end
  // before its start.
  let queue = Promise.resolve();
  const run = (args, payload) =>
    (queue = queue.then(() => call(args, payload)).catch(() => ""));
  const hook = (ctx, event, extra) =>
    run(["hook", "pi"], { ...base(ctx), hook_event_name: event, ...extra });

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
    hook(ctx, "UserPromptSubmit", { prompt: event.prompt ?? "" });
    if (primed) return;
    primed = true;
    // The first prompt of a session gets Valkyrie's few rules; the rest is
    // the `valkyrie` skill, read when needed.
    const out = await run(["context-hook", "pi"], {
      ...base(ctx),
      hook_event_name: "SessionStart",
    });
    const text = field(out, "additionalContext");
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

  pi.on("ui_prompt_start", (event, ctx) => {
    hook(ctx, "UiPromptStart", { kind: event.kind, title: event.title ?? "" });
  });

  pi.on("ui_prompt_end", (_event, ctx) => {
    hook(ctx, "UiPromptEnd", { idle: ctx.isIdle() });
  });

  pi.on("agent_settled", (event, ctx) => {
    const last = lastAssistant(ctx);
    const extra = { aborted: event.aborted === true, last_assistant_message: text(last) };
    if (last?.stopReason === "error") extra.error = last.errorMessage ?? "error";
    hook(ctx, "Stop", extra);
  });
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

// A field of the hook's JSON answer, wherever it nests.
function field(out, name) {
  try {
    const doc = JSON.parse(out);
    return doc?.hookSpecificOutput?.[name] ?? doc?.[name];
  } catch {
    return undefined;
  }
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
