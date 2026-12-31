//! `valk hook <agent>`, `valk setup codex` and `valk setup copilot` (ADR-0005).
//!
//! The hook runs inside the agent on every event, so its contract is strict: print
//! nothing (stdout becomes model context on some events), always exit 0 (exit 2
//! blocks the agent), return in milliseconds, and do nothing outside Valkyrie.
//!
//! One exception, by the user's own accepted policy (ADR-0013 §5): on Claude's
//! `Stop`, when an active `ship` policy finds the work short of where the user
//! ships it, or `ci-fix` finds its pull request's checks failed, the hook prints
//! Claude's block with the policy's text, and tells the daemon the turn goes on. It's this hook rather than the context hook so the one
//! process that reports the stop also decides it: the queue never shows a turn
//! end the agent didn't take.
//!
//! Also on `Stop`, Claude's or Codex's: a turn that did work and ended without a
//! wrap-up is asked for one, once (backlog #357).
//!
//! The other: the merge guard (ADR-0015 §1). On `PreToolUse`, a shell command that
//! merges a pull request or pushes to the default branch gets Claude's "ask", a
//! confirm the user answers at their own terminal, or Codex's refusal.
//!
//! Before Claude's tool call, a peer's fix for its last failure (backlog #353),
//! left by the daemon, is claimed and printed as the call's context, once; with
//! the merge guard's answer when that comes too.
//!
//! None of those but the merge guard for a session whose profile is short of
//! `Full` (`$VALK_PROFILE`, backlog #453): it reports its state, and that's all.
//!
//! And a second look (backlog #352): after Claude's or Codex's tool call, a suggestion the
//! daemon left for this session is claimed and printed as the call's context,
//! once, and the payload says so, so the daemon takes the next call of that tool
//! as the attempt it's measured by.
//!
//! And a plan Claude writes to its own plans folder goes to the daemon, to be kept
//! as a doc (backlog #714, `plan_draft`); what Claude has to hear of that is printed
//! the same way, or as a block when the turn is ending.

use anyhow::{Context, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use valkyrie_proto::ClientMsg;

/// Longest string kept from a hook payload. Tool inputs can hold whole files.
const MAX_STRING: usize = 4096;
/// Payloads larger than this are dropped rather than forwarded.
const MAX_PAYLOAD: u64 = 8 * 1024 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_millis(300);
/// Longest a policy waits on `gh` for a pull request: Claude gives the
/// hook 5 s, and an unanswered lookup lets the stop through.
const GH_TIMEOUT: Duration = Duration::from_secs(3);
/// Longest a policy waits on the daemon for the session's backlog item.
const ITEM_TIMEOUT: Duration = Duration::from_millis(300);

/// Never fails; prints only a policy's block (see the module doc); errors only go
/// to `$VALK_HOOK_LOG` if set.
pub fn run(agent: &str, socket: &Path, ambient: bool) {
    // The session was launched with this hook in its own arguments.
    if ambient && std::env::var_os("VALK_SESSION_HOOKS").is_some() {
        drain();
        return;
    }
    let forwarded = forward(agent, socket);
    // Whatever `forward` left unread, before or after an error.
    drain();
    if let Err(e) = forwarded
        && let Some(path) = std::env::var_os("VALK_HOOK_LOG")
        && let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(log, "valk hook {agent}: {e:#}");
    }
}

/// Reads and drops what's left of the payload. The agent writes all of it before
/// it waits on the hook, so a hook that exits with input unread can hand it EPIPE.
pub fn drain() {
    let _ = std::io::copy(
        &mut std::io::stdin().take(MAX_PAYLOAD),
        &mut std::io::sink(),
    );
}

fn forward(agent: &str, socket: &Path) -> Result<()> {
    let Some(session) = std::env::var("VALK_SESSION").ok() else {
        // Not under Valkyrie (Codex hooks are global); `run` drains stdin.
        return Ok(());
    };
    let session = session.parse().context("bad VALK_SESSION")?;
    let sent_us = SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros() as u64;
    let mut raw = Vec::new();
    std::io::stdin()
        .take(MAX_PAYLOAD + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_PAYLOAD {
        anyhow::bail!("payload over {MAX_PAYLOAD} bytes, dropped");
    }
    let mut payload: Value = serde_json::from_slice(&raw)?;
    // A pi session on a Claude plan hears the plan's windows in each model
    // response's headers (backlog #446): the same reading Claude Code's status
    // line gives, for the same plan. Not a session event.
    if agent == "pi" && payload["hook_event_name"] == "Quota" {
        if let Some(limits) = valkyrie_agents::pi::plan_quota(&payload["headers"]) {
            let at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            crate::statusline::send(socket, valkyrie_proto::Quota { at, limits })?;
        }
        return Ok(());
    }
    // Before `slim`, which cuts long commands short.
    let reviewer = std::env::var_os(valkyrie_daemon::piece_review::REVIEWER_ENV).is_some();
    // Nothing of its own to build, prove or ship (backlog #732).
    let refiner = std::env::var_os(valkyrie_daemon::refine::REFINER_ENV).is_some();
    let repo: &dyn crate::guard::Repo = match reviewer {
        true => &crate::guard::ReadOnly,
        false => &crate::guard::Git,
    };
    let guard = merge_guard(agent, &mut payload, repo);
    // What the agent sent, before a Codex failure is renamed.
    let event = payload["hook_event_name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    if agent == "codex" {
        codex_failure(&mut payload);
    }
    if agent == "copilot" {
        copilot_transcript(&mut payload);
        copilot_reply(&mut payload);
        copilot_failure(&mut payload);
    }
    let plan = (agent == "claude")
        .then(|| crate::plan_draft::save(&payload, socket))
        .flatten();
    let mut payload = slim(payload);
    // The policies, the wrap-up nudge, a second look and a peer's fix are
    // steering, which a session on a profile short of `Full` goes without
    // (backlog #453). The merge guard above holds whatever the profile.
    let steered =
        valkyrie_proto::ContextProfile::from_env() == valkyrie_proto::ContextProfile::Full;
    let block = (steered && polices(agent) && !refiner)
        .then(|| policy_block(&mut payload))
        .flatten();
    let block = if steered {
        let turn = std::cell::LazyCell::new(my_turn);
        let stopped = event == "Stop" && polices(agent) && !reviewer && !refiner;
        let block = if stopped && valkyrie_tui::context_enabled() {
            let backlog = valkyrie_proto::state_dir().join("backlog");
            let backlog = valkyrie_context::backlog::Backlog::new(backlog);
            crate::step_ask::join(&mut payload, block, *turn, my_item, &backlog)
        } else {
            block
        };
        wrap_nudge(agent, &mut payload, block, || *turn)
    } else {
        block
    };
    let (plan, block) = match plan {
        Some(plan) if event == "Stop" => (None, Some(plan_block(&mut payload, block, &plan))),
        plan => (plan, block),
    };
    let look = (steered && matches!(agent, "claude" | "codex" | "pi" | "copilot"))
        .then(|| second_look(agent, &mut payload, &event, socket, session))
        .flatten();
    let look = crate::plan_draft::add(look, plan, &event);
    let fix = (steered && agent == "claude")
        .then(|| peer_fix(&mut payload, socket, session))
        .flatten();
    let guard = pre_answer(guard, fix);
    let sent = send(socket, session, agent, sent_us, payload);
    if let Some(look) = look {
        println!("{look}");
    }
    // Blocked whether or not the daemon heard: the policy is the user's either way.
    if let Some(reason) = block {
        println!(
            "{}",
            serde_json::json!({"decision": "block", "reason": reason})
        );
    }
    if let Some(decision) = guard {
        println!("{decision}");
    }
    sent
}

/// On a shell `PreToolUse`, the merge guard's answer: Claude's "ask",
/// so the user approves at their own terminal, or Codex's "deny", which has no
/// confirm of its own. The payload is marked so the daemon knows the confirm on
/// screen is the guard's and keeps other agents from answering it.
fn merge_guard(agent: &str, payload: &mut Value, repo: &dyn crate::guard::Repo) -> Option<Value> {
    if payload["hook_event_name"] != "PreToolUse"
        || !matches!(
            payload["tool_name"].as_str(),
            Some("Bash" | "PowerShell" | "shell")
        )
    {
        return None;
    }
    let command = payload["tool_input"]["command"].as_str()?;
    let cwd = PathBuf::from(payload["cwd"].as_str()?);
    let hit = crate::guard::check(command, &cwd, repo)?;
    let (decision, reason) = match agent {
        _ if repo.no_pushes() => (
            "deny",
            format!(
                "{} You're reviewing this pull request: don't change or merge it. Answer with \
                 `valk verdict` instead.",
                hit.what()
            ),
        ),
        "claude" => (
            "ask",
            format!(
                "Valkyrie merge guard: {} Merging is yours (ADR-0015): approve only if you asked for it.",
                hit.what()
            ),
        ),
        _ => (
            "deny",
            format!(
                "{} Merging is the user's (ADR-0015): don't merge or push to the default branch \
                 yourself. Tell the user the pull request is ready instead.",
                hit.what()
            ),
        ),
    };
    payload["valk_merge_guard"] = serde_json::json!({"kind": hit.kind(), "decision": decision});
    // Copilot reads the decision at the top level (backlog #444), not under
    // Claude's `hookSpecificOutput`.
    if agent == "copilot" {
        return Some(serde_json::json!({
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }));
    }
    Some(serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }
    }))
}

/// Codex sends no `PostToolUseFailure` (backlog #395): a main-thread PostToolUse
/// whose call its rollout records as failed becomes one, with Claude's `error`,
/// marked `valk_codex_failed`, so the daemon counts it as Claude's.
fn codex_failure(payload: &mut Value) {
    if payload["hook_event_name"] != "PostToolUse" || !payload["agent_id"].is_null() {
        return;
    }
    let (Some(rollout), Some(id)) = (
        payload["transcript_path"].as_str(),
        payload["tool_use_id"].as_str(),
    ) else {
        return;
    };
    if let Some(error) = valkyrie_agents::codex::failure(Path::new(rollout), id) {
        payload["hook_event_name"] = "PostToolUseFailure".into();
        payload["error"] = error.into();
        payload["valk_codex_failed"] = true.into();
    }
}

/// Copilot's `Stop` carries no reply text (backlog #442): the turn's last reply,
/// from its transcript, as Claude's `last_assistant_message`.
fn copilot_reply(payload: &mut Value) {
    if payload["hook_event_name"] != "Stop" || !payload["last_assistant_message"].is_null() {
        return;
    }
    let Some(transcript) = payload["transcript_path"].as_str() else {
        return;
    };
    if let Some(reply) = valkyrie_agents::copilot::final_answer(Path::new(transcript)) {
        payload["last_assistant_message"] = reply.into();
    }
}

/// Copilot names its transcript only on `Stop`; the daemon takes a session's
/// from `SessionStart` or a prompt (backlog #469), so every payload without one
/// gets the path its conversation id gives.
fn copilot_transcript(payload: &mut Value) {
    if payload["transcript_path"].is_string() {
        return;
    }
    let home = valkyrie_agents::copilot::home();
    let id = payload["session_id"]
        .as_str()
        .or(payload["sessionId"].as_str());
    if let Some(path) = id.and_then(|id| valkyrie_agents::copilot::transcript_in(&home, id)) {
        payload["transcript_path"] = path.to_string_lossy().into_owned().into();
    }
}

/// Copilot reports a failed shell call as a `PostToolUse` (backlog #461): a
/// main-thread one that exited non-zero becomes a `PostToolUseFailure`, with
/// Claude's `error`, marked `valk_copilot_failed`, so the daemon counts it.
fn copilot_failure(payload: &mut Value) {
    if !payload["agent_id"].is_null() {
        return;
    }
    if let Some(error) = valkyrie_agents::copilot::failure(payload) {
        payload["hook_event_name"] = "PostToolUseFailure".into();
        payload["error"] = error.into();
        payload["valk_copilot_failed"] = true.into();
    }
}

/// After a main-thread tool call, the second look the daemon left for this
/// session, claimed once, as the call's added context (backlog #352; Codex's,
/// #395). `event` is the one the agent sent, which its answer must name.
fn second_look(
    agent: &str,
    payload: &mut Value,
    event: &str,
    socket: &Path,
    session: valkyrie_proto::SessionId,
) -> Option<Value> {
    // Copilot reads a top-level `additionalContext` from `PostToolUse` (checked
    // live, backlog #461); its `PostToolUseFailure` answer is untested, so the
    // suggestion waits for the next call that sends `PostToolUse`.
    let events: &[&str] = match agent {
        "copilot" => &["PostToolUse"],
        _ => &["PostToolUse", "PostToolUseFailure"],
    };
    if !events.contains(&event) || !payload["agent_id"].is_null() {
        return None;
    }
    let path = valkyrie_context::ghost::pending(socket, session);
    // Nearly always absent: one stat on the hot path.
    if !path.exists() {
        return None;
    }
    let text = valkyrie_context::ghost::claim(&path)?;
    payload["valk_ghost_delivered"] = true.into();
    if agent == "copilot" {
        return Some(serde_json::json!({ "additionalContext": text }));
    }
    Some(serde_json::json!({
        "hookSpecificOutput": {"hookEventName": event, "additionalContext": text}
    }))
}

/// One answer per `PreToolUse`: a peer's fix rides in the merge guard's when
/// both come.
fn pre_answer(guard: Option<Value>, fix: Option<String>) -> Option<Value> {
    match (guard, fix) {
        (Some(mut decision), Some(fix)) => {
            decision["hookSpecificOutput"]["additionalContext"] = fix.into();
            Some(decision)
        }
        (None, Some(fix)) => Some(serde_json::json!({
            "hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": fix}
        })),
        (guard, None) => guard,
    }
}

/// Before a main-thread tool call, a peer's fix the daemon left for this
/// session's last failure (backlog #353), claimed once, for the call's context.
fn peer_fix(
    payload: &mut Value,
    socket: &Path,
    session: valkyrie_proto::SessionId,
) -> Option<String> {
    if payload["hook_event_name"] != "PreToolUse" || !payload["agent_id"].is_null() {
        return None;
    }
    let path = valkyrie_context::peerfix::pending(socket, session);
    // Nearly always absent: one stat on the hot path.
    if !path.exists() {
        return None;
    }
    let text = valkyrie_context::peerfix::claim(&path)?;
    payload["valk_peer_fix_delivered"] = true.into();
    Some(text)
}

fn send(
    socket: &Path,
    session: valkyrie_proto::SessionId,
    agent: &str,
    sent_us: u64,
    payload: Value,
) -> Result<()> {
    let frame = valkyrie_proto::codec::encode(&ClientMsg::Hook {
        session,
        agent: agent.to_owned(),
        sent_us,
        payload,
    })?;
    if let Some(dir) = socket.parent() {
        valkyrie_proto::ensure_private_dir(dir)?;
    }
    // The daemon reads the whole frame before it sees EOF, so nothing to wait for.
    valkyrie_proto::ipc::exchange(socket, &frame, false, SEND_TIMEOUT)
        .with_context(|| format!("connect {}", socket.display()))?;
    Ok(())
}

/// Whether `agent`'s `Stop` hook can keep a turn going, so the policies answer
/// its stops: Claude's, Codex's since 0.177.0 (backlog #356),
/// which takes the same `{"decision": "block", "reason": …}` and marks the next
/// stop `stop_hook_active`, pi's, whose extension sends Stop from
/// `agent_before_settle` and continues the run with the reason (backlog #429),
/// and Copilot's, which takes Claude's block and starts another turn from the
/// reason, marking the next stop `stop_hook_active` (checked live, #442/#444).
fn polices(agent: &str) -> bool {
    matches!(agent, "claude" | "codex" | "pi" | "copilot")
}

/// On a main-thread `Stop`, the user's accepted policies: the text to
/// keep the turn going, with the payload marked so the daemon doesn't count a turn
/// end. `ship` (the user's habit with the project's settings over it, ADR-0016)
/// answers work short of where the user ships it; `ci-fix`, on where the
/// repository's `ci: gh` is accepted, answers a pull request whose checks failed,
/// at most [`policy::CI_FIX_LIMIT`] times per pull request, and marks the stop
/// after that `valk_ci_fix_spent`. Once per turn: Claude and Codex say
/// `stop_hook_active` when the stop follows a block.
fn policy_block(payload: &mut Value) -> Option<String> {
    use valkyrie_context::policy;
    use valkyrie_daemon::work;
    if payload["hook_event_name"] != "Stop"
        || !payload["agent_id"].is_null()
        || !valkyrie_tui::context_enabled()
    {
        return None;
    }
    // The stop right after a block: never blocked again, but `ci-fix` still looks,
    // since the agent may have spent its last try on a red PR.
    let active = payload["stop_hook_active"] == true;
    let cwd = PathBuf::from(payload["cwd"].as_str()?);
    // A session that took another item works it where that item's branch is,
    // which its cwd may not be; the policies are that project's. A
    // cwd in another session's checkout (its shell moved there) isn't its work.
    let item = my_item();
    let launch = std::env::var_os(work::LAUNCH_ENV).map(PathBuf::from);
    let dir = work::judged(&cwd, item.as_ref(), launch.as_deref())?;
    let root = valkyrie_context::project::root(&dir);
    let store = valkyrie_context::Store::new(crate::context::store_base());
    let (project, user) = (
        store.load(&root),
        store.load(&valkyrie_context::project::user()),
    );
    // The user's habit holds in the repository the session was started in, not
    // in one it reached on an aside (#406): a session started for machine upkeep
    // that makes a one-line change in a personal repository isn't project work,
    // even once it took an item there. That repository's own `until` still holds.
    let started_elsewhere = launch
        .as_deref()
        .is_some_and(|l| l.exists() && valkyrie_context::project::root(l) != root);
    let ship = policy::ship(&project, &user)
        .filter(|_| !active)
        .filter(|s| !(started_elsewhere && matches!(s.until.1, policy::Source::User(_))));
    let ci = policy::ci(&project).filter(|(ci, _)| *ci != policy::Ci::None);
    if ship.is_none() && ci.is_none() {
        return None;
    }
    // Nothing past a push matters unless a policy looks at the pull request.
    let ask = ci.is_some()
        || ship
            .as_ref()
            .is_some_and(|s| s.until.0 == policy::Until::Pr);
    let seen = std::cell::RefCell::new(None);
    let pr = |dir: &Path, which: &str| {
        if !ask {
            return work::Pr::Unknown;
        }
        let pr = work::gh_pr(dir, which, GH_TIMEOUT);
        *seen.borrow_mut() = Some(pr.clone());
        pr
    };
    // Read in the launch when work left there is what's short (#415).
    let (state, branch, url, dir) = work::state_for(&dir, item.as_ref(), launch.as_deref(), &pr)?;
    let branch = branch.unwrap_or_default();
    let named = |source: policy::Source| match source {
        policy::Source::User(id) => (id, "user"),
        policy::Source::Project(id) => (id, "project"),
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if let Some(ship) = ship
        && policy::short(&ship, state.as_str())
        && !work::ships_local(&dir, &branch)
    {
        let head = work::head_commit(&dir);
        let text = ship_block(&store, &root, &ship, state, &branch, head.as_deref(), now)?;
        let (policy, scope) = named(ship.until.1);
        payload["valk_continued"] = serde_json::json!({"template": "ship", "policy": policy,
            "scope": scope, "state": state.as_str(), "until": ship.until.0.as_str()});
        return Some(text);
    }
    let (mode, source) = ci?;
    if mode == policy::Ci::Agent {
        // Valkyrie can't read this CI, so it asks once per pushed head (ADR-0016
        // §5). Never on the stop right after a block, and never without a head to
        // count it against: uncounted, it could go on forever.
        let (true, work::State::Clean, Some(url)) = (!active, state, url) else {
            return None;
        };
        let Some(work::Pr::Open { head, .. }) = seen.take() else {
            return None;
        };
        if head.is_empty() {
            return None;
        }
        let block = store
            .record_ci_agent(&root, &url, &head, now, policy::CI_FIX_LIMIT)
            .ok()??;
        let (policy, scope) = named(source);
        payload["valk_continued"] = serde_json::json!({"template": "ci-fix", "mode": "agent",
            "policy": policy, "scope": scope, "state": state.as_str(), "pr": url, "block": block});
        return Some(policy::ci_agent(
            source,
            policy::checks(&project).as_ref(),
            &url,
            block,
        ));
    }
    if state != work::State::PrRed {
        return None;
    }
    let url = url?;
    let Some(work::Pr::Open { failed, head, .. }) = seen.take() else {
        return None;
    };
    let (policy, scope) = named(source);
    // Every failure a check cancelled before it ran (no runner, #465): rerun them,
    // no code change and no fix spent, at most `CI_RERUN_LIMIT` times a pushed
    // head. Past that the stop goes through, marked as the user's.
    if policy::only_cancelled(&failed, &head) {
        let spent = |payload: &mut Value| {
            payload["valk_ci_fix_spent"] =
                serde_json::json!({"pr": url, "reruns": policy::CI_RERUN_LIMIT});
        };
        if active {
            if store.ci_reruns(&root, &url, &head) >= policy::CI_RERUN_LIMIT {
                spent(payload);
            }
            return None;
        }
        let Some(rerun) = store
            .record_ci_rerun(&root, &url, &head, now, policy::CI_RERUN_LIMIT)
            .ok()?
        else {
            spent(payload);
            return None;
        };
        payload["valk_continued"] = serde_json::json!({"template": "ci-fix", "mode": "rerun",
            "policy": policy, "scope": scope, "state": state.as_str(), "pr": url, "rerun": rerun});
        return Some(policy::ci_rerun(source, &url, &branch, &failed, rerun));
    }
    // Past the limit the stop goes through, marked so the queue shows the PR as
    // the user's to look at rather than finished.
    let spent = |payload: &mut Value| {
        payload["valk_ci_fix_spent"] =
            serde_json::json!({"pr": url, "blocks": policy::CI_FIX_LIMIT});
    };
    if active {
        if store.ci_fix_blocks(&root, &url, now) >= policy::CI_FIX_LIMIT {
            spent(payload);
        }
        return None;
    }
    // Uncounted (the store can't be written), it could go on forever: no block.
    let Some(block) = store
        .record_ci_fix(&root, &url, now, policy::CI_FIX_LIMIT)
        .ok()?
    else {
        spent(payload);
        return None;
    };
    payload["valk_continued"] = serde_json::json!({"template": "ci-fix", "policy": policy,
        "scope": scope, "state": state.as_str(), "pr": url, "block": block});
    Some(policy::ci_fix(
        source,
        policy::checks(&project).as_ref(),
        &url,
        &branch,
        &failed,
        block,
    ))
}

/// The `ship` block for a stop in `state`, short of what `ship` asks for, on
/// `branch` at `head`. Committed work asks once per head and state: pushed with
/// no pull request, the branch may be up only to run CI (#88); not pushed, the
/// push may have been refused (#406). An agent told once that still stops has a
/// reason. Uncommitted work asks every time, as any does when the store can't
/// count.
fn ship_block(
    store: &valkyrie_context::Store,
    root: &Path,
    ship: &valkyrie_context::policy::Ship,
    state: valkyrie_daemon::work::State,
    branch: &str,
    head: Option<&str>,
    now: u64,
) -> Option<String> {
    use valkyrie_daemon::work::State;
    if matches!(state, State::NoPr | State::Unpushed)
        && let Some(head) = head
        && let Ok(false) = store.record_ship_block(root, branch, state.as_str(), head, now)
    {
        return None;
    }
    Some(valkyrie_context::policy::reason(
        ship,
        state.as_str(),
        branch,
    ))
}

/// On a main-thread `Stop` of a turn that did work and didn't wrap up, the
/// wrap-up nudge (backlog #357, doc 14 phase 3): once, never on the stop right
/// after a block, and not when the turn ended on a question or waits on a
/// permission. A policy's own block (`block`) keeps the stop and gets a line
/// asking for the wrap-up too, since the stop after it is never nudged. Codex
/// blocks the same way (backlog #356). Every such stop is stamped `valk_turn`
/// with what was seen, so `valk pings` can say how often agents wrap up
/// unprompted.
fn wrap_nudge(
    agent: &str,
    payload: &mut Value,
    block: Option<String>,
    turn: impl FnOnce() -> Option<valkyrie_context::lifecycle::Turn>,
) -> Option<String> {
    if payload["hook_event_name"] != "Stop"
        || !payload["agent_id"].is_null()
        || !polices(agent)
        || !valkyrie_tui::context_enabled()
    {
        return block;
    }
    match turn() {
        Some(turn) => nudge_stop(payload, block, turn),
        None => block,
    }
}

/// [`wrap_nudge`] for a main-thread stop whose turn the daemon described.
fn nudge_stop(
    payload: &mut Value,
    block: Option<String>,
    turn: valkyrie_context::lifecycle::Turn,
) -> Option<String> {
    use valkyrie_context::lifecycle;
    let active = payload["stop_hook_active"] == true;
    let due = lifecycle::nudge(turn, active, payload["last_assistant_message"].as_str());
    payload["valk_turn"] = serde_json::json!({"worked": turn.worked, "wrapped": turn.wrapped,
        "nudged": due, "after_block": active});
    if !due {
        return block;
    }
    match block {
        Some(text) => Some(format!("{text}\n\n{}", lifecycle::NUDGE_TOO)),
        None => {
            payload["valk_continued"] = serde_json::json!({"template": "wrap"});
            Some(lifecycle::NUDGE.to_owned())
        }
    }
}

/// Keeps the turn going for what the agent has to hear of the plan it left in its
/// plans folder, with any other block.
fn plan_block(payload: &mut Value, block: Option<String>, plan: &str) -> String {
    match block {
        Some(block) => format!("{plan}\n\n{block}"),
        None => {
            payload["valk_continued"] = serde_json::json!({"template": "plan"});
            plan.to_owned()
        }
    }
}

/// What the daemon saw of this session's turn (`ClientMsg::MyTurn`); none when
/// it can't say in time, and the stop goes through.
fn my_turn() -> Option<valkyrie_context::lifecycle::Turn> {
    let socket = std::env::var_os("VALK_SOCKET")?;
    let frame = valkyrie_proto::codec::encode(&ClientMsg::MyTurn { req: 1 }).ok()?;
    let body =
        valkyrie_proto::ipc::exchange(Path::new(&socket), &frame, true, ITEM_TIMEOUT).ok()?;
    match serde_json::from_slice(&body).ok()? {
        valkyrie_proto::ServerMsg::Ok {
            reply:
                valkyrie_proto::Reply::Turn {
                    wrapped,
                    worked,
                    asking,
                },
            ..
        } => Some(valkyrie_context::lifecycle::Turn {
            wrapped,
            worked,
            asking,
        }),
        _ => None,
    }
}

/// The backlog item this session is on (`ClientMsg::MyItem`), asked of the daemon
/// that runs it. Blocking, and quick to give up: none, and the stop is read in
/// its cwd as before.
pub(crate) fn my_item() -> Option<valkyrie_proto::Item> {
    let socket = std::env::var_os("VALK_SOCKET")?;
    let frame = valkyrie_proto::codec::encode(&ClientMsg::MyItem { req: 1 }).ok()?;
    let body =
        valkyrie_proto::ipc::exchange(Path::new(&socket), &frame, true, ITEM_TIMEOUT).ok()?;
    match serde_json::from_slice(&body).ok()? {
        valkyrie_proto::ServerMsg::Ok {
            reply: valkyrie_proto::Reply::Item { item, .. },
            ..
        } => Some(*item),
        _ => None,
    }
}

/// Drops tool output and caps long strings; the final reply is kept whole because
/// its last lines are the summary.
fn slim(mut payload: Value) -> Value {
    if let Some(map) = payload.as_object_mut() {
        map.remove("tool_response");
        for (key, value) in map.iter_mut() {
            if key != "last_assistant_message" {
                cap_strings(value);
            }
        }
    }
    payload
}

fn cap_strings(value: &mut Value) {
    match value {
        Value::String(s) if s.len() > MAX_STRING => {
            let mut end = MAX_STRING;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
            s.push('…');
        }
        Value::Array(items) => items.iter_mut().for_each(cap_strings),
        Value::Object(map) => map.values_mut().for_each(cap_strings),
        _ => {}
    }
}

/// The command line Codex runs; its hash is what `/hooks` trusts, so it must not
/// change between runs. The redirect and `|| true` keep even a stale or missing
/// binary at that path from printing or blocking the agent.
pub fn codex_command(exe: &Path) -> String {
    format!("{} hook codex 2>/dev/null || true", quote(exe))
}

/// The context hook's command line, as stable as `codex_command`.
pub fn codex_context_command(exe: &Path) -> String {
    format!("{} context-hook codex 2>/dev/null || true", quote(exe))
}

/// `exe` single-quoted for a POSIX shell; with forward slashes on Windows, where
/// hooks run in Git Bash.
fn quote(exe: &Path) -> String {
    let exe = exe.to_string_lossy();
    let exe = if cfg!(windows) {
        exe.replace('\\', "/")
    } else {
        exe.into_owned()
    };
    format!("'{}'", exe.replace('\'', r"'\''"))
}

pub fn codex_hooks_path() -> PathBuf {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| valkyrie_proto::home_dir().join(".codex"));
    home.join("hooks.json")
}

/// Adds (or with `remove`, takes out) Valkyrie's Codex hooks. Keeps every other hook,
/// backs the file up first, and writes atomically.
pub fn setup_codex(exe: &Path, path: &Path, remove: bool, dry_run: bool) -> Result<()> {
    let command = codex_command(exe);
    let context = codex_context_command(exe);
    // Write through a symlinked hooks.json (e.g. one kept in a dotfiles repo).
    let resolved = std::fs::canonicalize(path).ok();
    let path = resolved.as_deref().unwrap_or(path);
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(
            serde_json::from_str::<Value>(&text)
                .with_context(|| format!("{} is not valid JSON", path.display()))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    if remove && existing.is_none() {
        println!("{} does not exist; nothing to remove", path.display());
        return Ok(());
    }
    let doc = existing.clone().unwrap_or(Value::Null);
    let updated = if remove {
        valkyrie_agents::codex::remove_hooks(doc, &[&command, &context])
    } else {
        valkyrie_agents::codex::install_hooks(doc, &command, &context)
    };
    let text = serde_json::to_string_pretty(&updated)? + "\n";
    if dry_run {
        print!("{text}");
        return Ok(());
    }
    if existing.as_ref() == Some(&updated) {
        println!("{} already up to date", path.display());
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mode = std::fs::metadata(path).ok().map(|m| m.permissions());
    if existing.is_some() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let backup = path.with_extension(format!("json.bak-{stamp}"));
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)?;
        std::io::copy(&mut std::fs::File::open(path)?, &mut out)?;
        println!("backed up to {}", backup.display());
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Some(mode) = mode {
        std::fs::set_permissions(&tmp, mode)?;
    }
    std::fs::rename(&tmp, path)?;
    if remove {
        println!("removed Valkyrie hooks from {}", path.display());
    } else {
        println!("installed Valkyrie hooks in {}", path.display());
        println!("Next: start codex once and run /hooks to review and trust them.");
        println!(
            "They run `{command}` and `{context}`; moving the binary means trusting them again."
        );
    }
    Ok(())
}

/// The command lines Copilot runs for `valk hook copilot` and `valk
/// context-hook copilot`, quiet and never failing as Codex's are.
pub fn copilot_commands(exe: &Path) -> (String, String) {
    let exe = quote(exe);
    (
        format!("{exe} hook copilot 2>/dev/null || true"),
        format!("{exe} context-hook copilot 2>/dev/null || true"),
    )
}

/// Valkyrie's file among Copilot's user hooks: `$COPILOT_HOME/hooks/valkyrie.json`,
/// else `~/.copilot/hooks/valkyrie.json`.
pub fn copilot_hooks_path() -> PathBuf {
    valkyrie_agents::copilot::home()
        .join("hooks")
        .join(valkyrie_agents::copilot::HOOKS_FILE)
}

/// Writes (or with `remove`, deletes) Valkyrie's Copilot hooks file. The file is
/// Valkyrie's alone, so it's written whole; Copilot merges it with the others in
/// the folder.
pub fn setup_copilot(exe: &Path, path: &Path, remove: bool, dry_run: bool) -> Result<()> {
    if remove {
        if !path.exists() {
            println!("{} does not exist; nothing to remove", path.display());
        } else if dry_run {
            println!("would delete {}", path.display());
        } else {
            std::fs::remove_file(path).with_context(|| format!("delete {}", path.display()))?;
            println!("removed {}", path.display());
        }
        return Ok(());
    }
    let (command, context) = copilot_commands(exe);
    let doc = valkyrie_agents::copilot::hooks_file(&command, &context);
    let text = serde_json::to_string_pretty(&doc)? + "\n";
    if dry_run {
        print!("{text}");
        return Ok(());
    }
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        println!("{} already up to date", path.display());
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    println!("installed Valkyrie hooks in {}", path.display());
    println!("Copilot loads hooks when it starts: restart any copilot already running.");
    Ok(())
}

/// Claude Code's user settings: `$CLAUDE_CONFIG_DIR/settings.json`, else
/// `~/.claude/settings.json`.
pub fn claude_settings_path() -> PathBuf {
    claude_home().join("settings.json")
}

/// Claude Code's folder: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub(crate) fn claude_home() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| valkyrie_proto::home_dir().join(".claude"))
}

/// Puts Valkyrie's hooks in Claude Code's own settings, or takes them out, to match
/// the Context setting. It is how a `claude` typed in a Valkyrie shell (which
/// Valkyrie never launched, so could not hand `--settings`) still gets the
/// project's decisions, and still has its corrections read and its edits told to
/// the other agents. Best effort: a settings file that can't be edited costs
/// the feature there, not the caller anything.
///
/// A debug build (the test suite's daemons) leaves the real settings alone unless
/// `$CLAUDE_CONFIG_DIR` names where to put the hook.
pub fn sync_claude(on: bool) {
    if !syncs_claude() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let path = claude_settings_path();
    // Not installing into a Claude Code that was never set up here.
    if on && !path.parent().is_some_and(Path::is_dir) {
        return;
    }
    if let Err(e) = setup_claude(&exe, &path, !on, false, true) {
        tracing::warn!("claude settings not updated: {e:#}");
    }
}

/// Whether this build touches Claude Code's settings: a debug one only those of a
/// `CLAUDE_CONFIG_DIR` it was given.
fn syncs_claude() -> bool {
    !cfg!(debug_assertions) || std::env::var_os("CLAUDE_CONFIG_DIR").is_some()
}

/// Claude Code's settings, when `sync_claude` keeps Valkyrie's hooks in them: the
/// Context setting is on and Claude Code was set up here.
pub fn claude_synced_settings() -> Option<PathBuf> {
    let path = claude_settings_path();
    let there = path.parent().is_some_and(Path::is_dir);
    (syncs_claude() && valkyrie_tui::context_enabled() && there).then_some(path)
}

/// Adds (or with `remove`, takes out) the ambient hooks in Claude Code's settings. Keeps everything else, writes atomically, and keeps one backup of the
/// file as it was before Valkyrie first changed it. `quiet` prints nothing.
pub fn setup_claude(
    exe: &Path,
    path: &Path,
    remove: bool,
    dry_run: bool,
    quiet: bool,
) -> Result<()> {
    let say = |text: String| {
        if !quiet {
            println!("{text}");
        }
    };
    // Write through a symlinked settings.json (e.g. one kept in a dotfiles repo).
    let resolved = std::fs::canonicalize(path).ok();
    let path = resolved.as_deref().unwrap_or(path);
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(
            serde_json::from_str::<Value>(&text)
                .with_context(|| format!("{} is not valid JSON", path.display()))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    if remove && existing.is_none() {
        say(format!(
            "{} does not exist; nothing to remove",
            path.display()
        ));
        return Ok(());
    }
    let doc = existing.clone().unwrap_or(Value::Null);
    let updated = if remove {
        valkyrie_agents::remove_ambient(doc)
    } else {
        valkyrie_agents::install_ambient(doc, exe)
    };
    let text = serde_json::to_string_pretty(&updated)? + "\n";
    if dry_run {
        print!("{text}");
        return Ok(());
    }
    if existing.as_ref() == Some(&updated) {
        say(format!("{} already up to date", path.display()));
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mode = std::fs::metadata(path).ok().map(|m| m.permissions());
    if existing.is_some() {
        let backup = path.with_extension("json.valkyrie-bak");
        if !backup.exists() {
            std::fs::copy(path, &backup)?;
            say(format!("backed up to {}", backup.display()));
        }
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Some(mode) = mode {
        std::fs::set_permissions(&tmp, mode)?;
    }
    std::fs::rename(&tmp, path)?;
    if remove {
        say(format!("removed Valkyrie's hooks from {}", path.display()));
    } else {
        say(format!("installed Valkyrie's hooks in {}", path.display()));
    }
    Ok(())
}

/// Writes the tutor as a Claude Code skill in `skills` (`<dir>/valk-tutor/SKILL.md`),
/// so `/valk-tutor` starts it in any Claude session; with `remove`, takes it out.
/// `valk` is the command the skill's agent runs. Only `valk setup claude` does
/// this: the hooks Valkyrie keeps in sync on its own don't touch your skills.
pub fn setup_tutor_skill(valk: &str, skills: &Path, remove: bool, dry_run: bool) -> Result<()> {
    let dir = skills.join(valkyrie_context::tutor::SKILL);
    let path = dir.join("SKILL.md");
    let text = valkyrie_context::tutor::skill(valk);
    if dry_run {
        let verb = if remove { "remove" } else { "write" };
        println!("would {verb} {}", path.display());
        return Ok(());
    }
    if remove {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()))?;
            println!("removed the /valk-tutor skill");
        }
        return Ok(());
    }
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    std::fs::write(&path, text).with_context(|| format!("write {}", path.display()))?;
    println!("installed the /valk-tutor skill in {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_policy_block_on_an_unwrapped_turn_asks_for_the_wrap_up_too() {
        let turn = valkyrie_context::lifecycle::Turn {
            wrapped: false,
            worked: true,
            asking: false,
        };
        let mut p = json!({"hook_event_name": "Stop", "stop_hook_active": false,
            "valk_continued": {"template": "ship", "policy": 3}});
        let text = nudge_stop(&mut p, Some("Push it.".into()), turn).unwrap();
        assert!(text.starts_with("Push it.\n\n"));
        assert!(text.contains("valk wrap"));
        // The policy's block stands; it's still the policy's stop.
        assert_eq!(p["valk_continued"]["template"], "ship");
        assert_eq!(p["valk_turn"]["nudged"], true);
    }

    #[test]
    fn slim_drops_tool_output_and_caps_strings_but_keeps_the_reply() {
        let long = "é".repeat(MAX_STRING);
        let p = slim(json!({
            "tool_response": "huge",
            "tool_input": {"content": long, "list": [long]},
            "last_assistant_message": long,
        }));
        assert!(p.get("tool_response").is_none());
        let capped = p["tool_input"]["content"].as_str().unwrap();
        assert!(capped.len() <= MAX_STRING + '…'.len_utf8() && capped.ends_with('…'));
        assert!(p["tool_input"]["list"][0].as_str().unwrap().ends_with('…'));
        assert_eq!(
            p["last_assistant_message"].as_str().unwrap().len(),
            long.len()
        );
    }

    /// A `ship` policy of `until: pr` from habit #1, and a fresh store for it.
    fn ship_fixture(name: &str) -> (valkyrie_context::Store, Fixture, policy::Ship) {
        let base = std::env::temp_dir().join(format!("valk-hook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let ship = policy::Ship {
            until: (policy::Until::Pr, policy::Source::User(1)),
            checks: None,
            ci: None,
        };
        (
            valkyrie_context::Store::new(base.join("context")),
            Fixture { base, root },
            ship,
        )
    }

    /// `ship_fixture`'s repository, in a folder deleted with it.
    struct Fixture {
        base: PathBuf,
        root: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    use valkyrie_context::policy;
    use valkyrie_daemon::work::State;

    #[test]
    fn ship_asks_once_per_pushed_head_not_every_turn() {
        let (store, at, ship) = ship_fixture("ship-once");
        let stop = |state, head, now| {
            ship_block(&store, &at.root, &ship, state, "fix/wip", Some(head), now).is_some()
        };
        // #88: a branch pushed only to run a CI reproduction, no pull request.
        assert!(stop(State::NoPr, "aaa", 1), "first stop on this head asks");
        assert!(
            !stop(State::NoPr, "aaa", 2),
            "the agent heard it; the next stop goes through"
        );
        assert!(!stop(State::NoPr, "aaa", 3), "and the one after");
        assert!(stop(State::NoPr, "bbb", 4), "a new push asks again");
        // #406: committed, not pushed (the push may have been refused): once per
        // head too, and pushing that head is a new question.
        assert!(stop(State::Unpushed, "ccc", 5));
        assert!(!stop(State::Unpushed, "ccc", 6));
        assert!(
            stop(State::NoPr, "ccc", 6),
            "pushed: asked about the pull request"
        );
        // Uncommitted work is kept going every time.
        assert!(stop(State::Uncommitted, "ccc", 7));
        assert!(stop(State::Uncommitted, "ccc", 8));
    }

    #[test]
    fn ship_tells_the_agent_how_to_say_it_isnt_finished() {
        let (store, at, ship) = ship_fixture("ship-text");
        let text = ship_block(
            &store,
            &at.root,
            &ship,
            State::NoPr,
            "fix/wip",
            Some("aaa"),
            1,
        )
        .unwrap();
        assert!(text.contains("isn't finished"), "{text}");
    }

    struct OnMain;

    impl crate::guard::Repo for OnMain {
        fn default_branch(&self, _: &Path) -> Option<String> {
            Some("main".into())
        }
        fn current_branch(&self, _: &Path) -> Option<String> {
            Some("feat/x".into())
        }
    }

    fn pre_tool(command: &str) -> Value {
        json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "cwd": "/repo",
               "tool_input": {"command": command}})
    }

    /// Copilot gets it at the top level, and only on `PostToolUse`
    /// (backlog #461).
    #[test]
    fn copilot_gets_the_second_look_at_the_top_level_on_post_tool_use() {
        let dir = std::env::temp_dir().join(format!("valk-look-cp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("d.sock");
        let path = valkyrie_context::ghost::pending(&socket, 9);
        valkyrie_context::ghost::leave(&path, "try the other flag").unwrap();
        let mut failed = json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash"});
        assert!(second_look("copilot", &mut failed, "PostToolUseFailure", &socket, 9).is_none());
        let mut post = json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"});
        let out = second_look("copilot", &mut post, "PostToolUse", &socket, 9).unwrap();
        assert_eq!(out["additionalContext"], "try the other flag");
        assert!(out["hookSpecificOutput"].is_null());
        assert_eq!(post["valk_ghost_delivered"], true);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copilot_payload_names_its_transcript_from_the_first_prompt() {
        let mut p = json!({"hook_event_name": "UserPromptSubmit", "session_id": "ab-12"});
        copilot_transcript(&mut p);
        let path = Path::new(p["transcript_path"].as_str().unwrap());
        assert!(
            path.ends_with(
                Path::new("session-state")
                    .join("ab-12")
                    .join("events.jsonl")
            ),
            "{}",
            path.display()
        );
        // Stop's own is kept.
        let mut stop = json!({"hook_event_name": "Stop", "session_id": "ab-12",
            "transcript_path": "/x/events.jsonl"});
        copilot_transcript(&mut stop);
        assert_eq!(stop["transcript_path"], "/x/events.jsonl");
        let mut odd = json!({"hook_event_name": "UserPromptSubmit", "session_id": "../x"});
        copilot_transcript(&mut odd);
        assert!(odd["transcript_path"].is_null());
    }

    #[test]
    fn a_copilot_shell_call_that_exits_non_zero_becomes_a_failure() {
        let mut p = json!({"hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_result": {"result_type": "success",
                "text_result_for_llm": "boom\n<shellId: 0 completed with exit code 2>"}});
        copilot_failure(&mut p);
        assert_eq!(p["hook_event_name"], "PostToolUseFailure");
        assert_eq!(p["error"], "Exit code 2\nboom");
        assert_eq!(p["valk_copilot_failed"], true);
        // A subagent's isn't the session's.
        let mut sub = json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "agent_id": "a",
            "tool_result": {"text_result_for_llm": "x\n<shellId: 0 completed with exit code 1>"}});
        copilot_failure(&mut sub);
        assert_eq!(sub["hook_event_name"], "PostToolUse");
    }

    #[test]
    fn a_second_look_is_handed_over_once_after_a_main_thread_tool_call() {
        let dir = std::env::temp_dir().join(format!("valk-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("d.sock");
        let path = valkyrie_context::ghost::pending(&socket, 7);
        let look = |p: &mut Value, socket: &Path, session| {
            let event = p["hook_event_name"].as_str().unwrap().to_owned();
            second_look("claude", p, &event, socket, session)
        };
        let failed = || json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash"});
        // Nothing left: nothing said, the payload untouched.
        let mut p = failed();
        assert_eq!(look(&mut p, &socket, 7), None);
        assert!(p["valk_ghost_delivered"].is_null());
        valkyrie_context::ghost::leave(&path, "Try X.").unwrap();
        // Not before a call, and not in a subagent's.
        let mut pre = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"});
        assert_eq!(look(&mut pre, &socket, 7), None);
        let mut sub = failed();
        sub["agent_id"] = "a1".into();
        assert_eq!(look(&mut sub, &socket, 7), None);
        // Another session's isn't this one's.
        assert_eq!(look(&mut failed(), &socket, 8), None);
        let mut p = failed();
        let out = look(&mut p, &socket, 7).unwrap();
        assert_eq!(
            out["hookSpecificOutput"]["hookEventName"],
            "PostToolUseFailure"
        );
        assert_eq!(out["hookSpecificOutput"]["additionalContext"], "Try X.");
        assert_eq!(p["valk_ghost_delivered"], true);
        assert_eq!(look(&mut failed(), &socket, 7), None);
        // Codex's: a failure the hook renamed is answered as what Codex sent.
        valkyrie_context::ghost::leave(&path, "Try Y.").unwrap();
        let mut p = failed();
        let out = second_look("claude", &mut p, "PostToolUse", &socket, 7).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PostToolUse");
        assert_eq!(out["hookSpecificOutput"]["additionalContext"], "Try Y.");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_codex_call_its_rollout_says_failed_is_sent_as_a_failure() {
        let dir = std::env::temp_dir().join(format!("valk-codex-hook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rollout = dir.join("rollout.jsonl");
        let item = |id: &str, code: i64| {
            json!({"type": "event_msg", "payload": {"type": "item_completed", "item": {
                "id": id, "status": if code == 0 { "completed" } else { "failed" },
                "exit_code": code, "aggregated_output": "out"}}})
            .to_string()
        };
        std::fs::write(&rollout, format!("{}\n{}\n", item("e1", 1), item("e2", 0))).unwrap();
        let post = |id: &str| {
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_use_id": id,
                   "transcript_path": rollout, "tool_response": "out"})
        };
        let mut p = post("e1");
        codex_failure(&mut p);
        assert_eq!(p["hook_event_name"], "PostToolUseFailure");
        assert_eq!(p["error"], "Exit code 1\nout");
        assert_eq!(p["valk_codex_failed"], true);
        // Worked, a subagent's, or before the call: as sent.
        for mut p in [
            post("e2"),
            {
                let mut p = post("e1");
                p["agent_id"] = "a1".into();
                p
            },
            {
                let mut p = post("e1");
                p["hook_event_name"] = "PreToolUse".into();
                p
            },
        ] {
            let before = p.clone();
            codex_failure(&mut p);
            assert_eq!(p, before);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_peers_fix_is_handed_over_once_before_a_main_thread_tool_call() {
        let dir = std::env::temp_dir().join(format!("valk-fix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("d.sock");
        let path = valkyrie_context::peerfix::pending(&socket, 7);
        let pre = || pre_tool("cargo build");
        let mut p = pre();
        assert_eq!(peer_fix(&mut p, &socket, 7), None);
        assert!(p["valk_peer_fix_delivered"].is_null());
        valkyrie_context::ghost::leave(&path, "Peer: try Y.").unwrap();
        // Not after a call, not in a subagent's, not another session's.
        let mut post = json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"});
        assert_eq!(peer_fix(&mut post, &socket, 7), None);
        let mut sub = pre();
        sub["agent_id"] = "a1".into();
        assert_eq!(peer_fix(&mut sub, &socket, 7), None);
        assert_eq!(peer_fix(&mut pre(), &socket, 8), None);
        let mut p = pre();
        let fix = peer_fix(&mut p, &socket, 7).unwrap();
        assert_eq!(fix, "Peer: try Y.");
        assert_eq!(p["valk_peer_fix_delivered"], true);
        assert_eq!(peer_fix(&mut pre(), &socket, 7), None);
        // Alone, it's the call's context; with the merge guard, it rides along.
        let out = pre_answer(None, Some(fix.clone())).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert_eq!(
            out["hookSpecificOutput"]["additionalContext"],
            "Peer: try Y."
        );
        let mut payload = pre_tool("gh pr merge 81 --squash");
        let guard = merge_guard("claude", &mut payload, &OnMain);
        let out = pre_answer(guard, Some(fix)).unwrap();
        assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "ask");
        assert_eq!(
            out["hookSpecificOutput"]["additionalContext"],
            "Peer: try Y."
        );
        assert_eq!(pre_answer(None, None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_merge_guard_asks_claude_and_marks_the_payload() {
        let mut payload = pre_tool("gh pr merge 81 --squash");
        let out = merge_guard("claude", &mut payload, &OnMain).unwrap();
        let answer = &out["hookSpecificOutput"];
        assert_eq!(answer["hookEventName"], "PreToolUse");
        assert_eq!(answer["permissionDecision"], "ask");
        assert!(
            answer["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .contains("merges a pull request")
        );
        assert_eq!(
            payload["valk_merge_guard"],
            json!({"kind": "merge", "decision": "ask"})
        );
    }

    /// A reviewer (backlog #571) may push nothing, and gets no confirm to wait at.
    #[test]
    fn a_reviewers_pushes_and_merges_are_refused() {
        let ask = |command: &str| {
            let mut payload = serde_json::json!({
                "hook_event_name": "PreToolUse", "tool_name": "Bash", "cwd": "/w",
                "tool_input": {"command": command},
            });
            merge_guard("claude", &mut payload, &crate::guard::ReadOnly)
        };
        for command in [
            "git push origin HEAD:feat/x",
            "gh pr merge 12",
            "cd a && git push",
        ] {
            let out = ask(command).expect(command);
            assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny");
        }
        assert!(ask("git fetch origin && git diff main...HEAD").is_none());
    }

    #[test]
    fn the_merge_guard_refuses_codex() {
        let mut payload = pre_tool("git push origin HEAD:main");
        let out = merge_guard("codex", &mut payload, &OnMain).unwrap();
        let answer = &out["hookSpecificOutput"];
        assert_eq!(answer["permissionDecision"], "deny");
        let reason = answer["permissionDecisionReason"].as_str().unwrap();
        assert!(reason.contains("default branch (main)") && reason.contains("is ready"));
    }

    /// Copilot reads the decision at the top level (backlog #444).
    #[test]
    fn the_merge_guard_refuses_copilot_at_the_top_level() {
        let mut payload = pre_tool("gh pr merge 81 --squash");
        let out = merge_guard("copilot", &mut payload, &OnMain).unwrap();
        assert_eq!(out["permissionDecision"], "deny");
        assert!(out["hookSpecificOutput"].is_null());
        let reason = out["permissionDecisionReason"].as_str().unwrap();
        assert!(reason.contains("merges a pull request"), "{reason}");
        assert_eq!(
            payload["valk_merge_guard"],
            json!({"kind": "merge", "decision": "deny"})
        );
        assert!(polices("copilot"));
    }

    #[test]
    fn the_merge_guard_leaves_everything_else_alone() {
        for mut payload in [
            pre_tool("git push -u origin feat/x"),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "cwd": "/repo",
                   "tool_input": {"command": "gh pr merge 81"}}),
            json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "cwd": "/repo",
                   "tool_input": {"command": "gh pr merge 81"}}),
        ] {
            assert!(merge_guard("claude", &mut payload, &OnMain).is_none());
            assert!(payload.get("valk_merge_guard").is_none());
        }
    }

    #[test]
    fn the_merge_guard_reads_the_whole_command_before_slim_cuts_it() {
        let long = format!("echo {} && gh pr merge 81", "x".repeat(MAX_STRING));
        let mut payload = pre_tool(&long);
        assert!(merge_guard("claude", &mut payload, &OnMain).is_some());
    }

    #[test]
    fn the_tutor_skill_goes_in_and_comes_out() {
        let skills = std::env::temp_dir().join(format!("vk-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&skills);
        setup_tutor_skill("/x/valk", &skills, false, false).unwrap();
        let path = skills.join("valk-tutor/SKILL.md");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("---\nname: valk-tutor\n"), "{text}");
        assert!(text.contains("/x/valk pane split"));
        // Again is a no-op, and a dry run writes nothing.
        setup_tutor_skill("/x/valk", &skills, false, false).unwrap();
        setup_tutor_skill("/x/valk", &skills, true, true).unwrap();
        assert!(path.exists());
        setup_tutor_skill("/x/valk", &skills, true, false).unwrap();
        assert!(!skills.join("valk-tutor").exists());
        let _ = std::fs::remove_dir_all(&skills);
    }

    #[test]
    fn codex_command_is_quoted_and_stable() {
        assert_eq!(
            codex_command(Path::new("/x/o'v/valk")),
            r"'/x/o'\''v/valk' hook codex 2>/dev/null || true"
        );
    }
}
