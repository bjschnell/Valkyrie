//! The block an agent gets at session start (ADR-0007 §6, reframed by ADR-0027):
//! the project's active decisions, dated, ranked and cut to a budget, an index of its skills (ADR-0011 §4),
//! and how to propose a new one.

use std::path::Path;
use valkyrie_proto::{Decision, DecisionKind, DecisionStatus};

/// About 1.5k tokens (DESIGN §6.5).
pub const BUDGET: usize = 6000;
/// Longest body shown per decision; the rest is a `valk decisions` away.
const MAX_SHOWN_BODY: usize = 500;
/// The skills' index, beside the decisions' budget: a line per skill, its body
/// read when needed.
pub const SKILL_BUDGET: usize = 1500;

fn how_to_propose(valk: &str) -> String {
    format!(
        "When you and the user settle something that should hold in future sessions (a \
         design choice, a constraint, a gotcha), propose it with `{valk} decide --kind \
         <decision|constraint|pattern|gotcha|fix> \"<title>\" \"<a sentence or two>\"`, \
         with `--scope <glob>` for the files it's about (agents then get it when they open \
         one). It goes to the user for review; propose sparingly. A procedure worth \
         repeating (steps, pitfalls, how to verify) is a skill: `{valk} decide --kind skill \
         \"<when to use it>\" -` with the steps on stdin.\n\nFix what you have to in order \
         to deliver your task, as part of this change. Anything else you find broken, keep \
         out of this change and file it: `{valk} todo add -k <bug|feature|chore|spike|debt> \"<title>\" \
         --body \"<what, how to reproduce it, how much it matters>\"`, after checking `{valk} \
         todo list --json`; if one already covers it, `{valk} todo note -i N` what you \
         found there instead. That's the right call, not a fix skipped. When your task is \
         done, say in a line what you filed (number and title). Offer to fix a find here \
         only when it's worth acting on now: it blocks the user's next step, or it's a real \
         bug the user would want dealt with before moving on. Otherwise leave it on the \
         backlog and don't ask. If the user says to go ahead here, that's enough: take it \
         with `{valk} todo take N --branch <branch>` and fix it on its own branch and pull \
         request. If \
         this session isn't on a backlog item and the user asks for work, check `{valk} todo \
         list --json` for an open item it matches; if one does, say which and take it with \
         `{valk} todo take N --branch <branch>` as you start. A take is refused while another \
         session is on the item: leave that one to it. If none matches, track the work with \
         `{valk} todo add --take -k <kind> \"<title>\" --branch <branch>`. Work that needs \
         more than one pull request is one feature item with a piece for each: `{valk} todo \
         add --parent N`, `--after M` where order matters, each body ending in a short \"Done \
         when:\" list. Work for one pull request stays one item. Either way, \
         `{valk} todo take N --pr <url>` once the pull request is open and `{valk} todo note \
         -i N` for what's left, so the user can follow and ship it. When the user says \
         something mid-build that changes what's agreed for its item (what they'd get, or how \
         they'd check it), propose those lines with `{valk} todo intent N --add \"<line>\"`, \
         `--reword \"<line>\" \"<new>\"` or `--drop \"<line>\"`, and build what's agreed until \
         they accept; a remark that changes none of that needs no asking. Never ship, accept or \
         merge on your own: those are the user's. To get one accepted, \
         `{valk} todo ask N` or `{valk} doc ask N` (a plan) asks them in this session; not for \
         finds you only filed.\n\nYou run in a Valkyrie tab: `{valk} \
         pane` splits it and runs, reads and waits on commands in the other panes \
         (`{valk} pane --help`); `{valk} status \"tests 41/50\"` shows progress on it. \
         End a turn that did work (changed files, opened or updated a pull request, or \
         needs something from the user) with `{valk} wrap --done \"<what got done>\" \
         [--left \"#N\"] [--you \"<verb + object, e.g. merge PR #12>\"] [--next \"...\"] \
         [--stage <building|in-pr|your-review|...>]` (MCP `set_wrap`): it's what the user \
         sees on your row, their move first, instead of asking you where things stand.\n\nShow the user a picture or mockup \
         you made with `{valk} show <file>... [--label \"after\"]` (MCP `show_picture`), not by \
         its path: it opens beside this session, on their phone too. An .html file opens as \
         a live page they can click through; keep its styles and scripts inside it, since it \
         gets no network.\n\nMarkdown meant for the user to read (a plan, \
         research, a report) goes in their docs folder, not a file in the repository or \
         /tmp: `{valk} doc write \"<title>\" -k <plan|research|report|note> -` with the \
         markdown on stdin (`--global` for one that isn't about this repository). To \
         revise a doc, yours or the user's: `{valk} doc read N`, then `{valk} doc edit N \
         --base <hash> -`.\n\nWhen something fails that an agent here may have hit \
         before, search this repository's past sessions for what failed and what fixed \
         it: `{valk} sessions search <words>` (MCP `search_sessions`). Hits are \
         unreviewed: check one before relying on it."
    )
}

/// What a session with the `valkyrie` skill loaded gets in place of
/// [`how_to_propose`] (backlog #533): when to load the skill, and the few things
/// the user's screens count on every session doing, kept in a line each.
fn skill_pointer(valk: &str) -> String {
    format!(
        "This session runs in Valkyrie, which keeps the user's backlog, docs and \
         decisions. Load the `valkyrie` skill (`valkyrie:valkyrie`) before you start or finish a task, file \
         something broken, propose a decision, or write a doc for the user: it says how \
         with `{valk}`. In short: file what you find broken outside your task with \
         `{valk} todo add`; end a turn that did work with `{valk} wrap` (MCP \
         `set_wrap`); never ship, accept or merge on your own, since those are the \
         user's."
    )
}

/// The `valkyrie` skill for agents that load skills on demand (pi, backlog
/// #389): what the session-start block says about working with Valkyrie, read
/// only when the agent needs it.
pub fn skill_file(valk: &str) -> String {
    format!(
        "---\nname: valkyrie\ndescription: \"How to reach the user's Valkyrie state with \
         the valk CLI (the decisions and skills the user accepted, the backlog, docs for \
         the user, wrap-ups, past agents' notes). Use it before starting or finishing a \
         task, when you find something broken outside your task, when writing a plan or \
         report for the user, or when a project decision may bear on what you're doing.\"\n---\n\n# Valkyrie\n\nThis session runs in Valkyrie, the \
         user's harness over their coding agents. It keeps what the user accepted \
         (decisions, procedures), their backlog and their docs.\n\nThe project's decisions: \
         `{valk} decisions` lists them, `{valk} decisions show <id>` prints one, `{valk} \
         decisions search <words>` finds the ones that bear on your task. Read the ones that \
         do before you start. A skill there (kind `skill`) is a procedure the user approved: \
         follow it when doing what it covers. The user's own habits, which hold in every \
         project: `{valk} decisions --user`.\n\n{}\n",
        how_to_propose(valk)
    )
}

/// What pi's first prompt opens with, before Claude's session-start block
/// (backlog #460): that Valkyrie is there, that its `valkyrie` skill says how to
/// reach it, and the one boundary. pi has no hooks file or MCP server of its own
/// to say these, as Claude's settings do.
pub fn pi_intro(root: &Path, valk: &str) -> String {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    format!(
        "This session runs in Valkyrie, which keeps the user's decisions, backlog and docs \
         for {name}. Load the `valkyrie` skill before starting or finishing a task, filing \
         something broken, or writing a doc for the user; it says how with `{valk}`. Never \
         ship, accept or merge on your own, and don't push to the default branch: merging \
         is the user's review (ADR-0015).\n\n"
    )
}

/// Where a bug in Valkyrie itself goes from a project that isn't Valkyrie (`root`):
/// its public GitHub issues, scrubbed of the user's private context, and only once
/// the user has read the draft. In Valkyrie's own repo the backlog is the tracker,
/// so this is empty there. Apart from the decisions' budget, like [`habits`].
pub fn upstream(root: &Path, valk: &str) -> String {
    if crate::project::is_user(root) || crate::project::is_valkyrie(root) {
        return String::new();
    }
    let repo = crate::project::VALKYRIE_REPO;
    format!(
        "\n\nA bug in Valkyrie itself (`{valk}`, its hooks, daemon or UIs), not in this \
         project, goes to its public issues: check `gh issue list -R {repo} --search \
         \"<words>\"`, then draft one with the steps, `{valk} --version` and the OS. Leave \
         out anything private: names, emails, hostnames, home paths, repo, project and \
         branch names, tokens, and this project's code or logs. Show the user the draft \
         and run `gh issue create -R {repo}` only once they've said yes."
    )
}

pub(crate) fn rank(kind: DecisionKind) -> u8 {
    match kind {
        DecisionKind::Constraint => 0,
        DecisionKind::Gotcha => 1,
        DecisionKind::Decision => 2,
        DecisionKind::Pattern => 3,
        DecisionKind::Fix => 4,
        // Enforced by the hooks, so its title is all an agent needs.
        DecisionKind::Policy => 5,
        DecisionKind::Skill => 6,
    }
}

/// What `text`'s mentions of `valk` take beyond the plain name's length. Kept off
/// the budget: from a binary that isn't on `$PATH` the command is its full path,
/// and a long one would cost decisions their bodies (backlog #595).
fn path_room(text: &str, valk: &str) -> usize {
    text.matches(valk).count() * valk.len().saturating_sub("valk".len())
}

/// The text to inject for `root`, given its decisions. Always says how to propose
/// (with `valk`, the command that runs Valkyrie), so a project with none yet can
/// start collecting them.
pub fn block(root: &Path, decisions: &[Decision], budget: usize, valk: &str) -> String {
    laid_out(root, decisions, budget, valk, false).0
}

/// The decisions a block showed: by id, with their body or as a title only.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Shown {
    /// Shown with their body (or with no body to show).
    pub whole: Vec<u32>,
    /// Shown as a title line only.
    pub titles: Vec<u32>,
}

/// [`block`], and which decisions it showed and how, for the serving log
/// (ADR-0014 §5). Skills aren't in it: their reads are measured instead.
///
/// With `skill`, the session has the `valkyrie` skill loaded, so the block ends
/// with a pointer to it instead of how to propose, file and wrap in full.
pub fn laid_out(
    root: &Path,
    decisions: &[Decision],
    budget: usize,
    valk: &str,
    skill: bool,
) -> (String, Shown) {
    let mut seen = Shown::default();
    let propose = if skill {
        skill_pointer(valk)
    } else {
        how_to_propose(valk)
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (skills, mut active): (Vec<&Decision>, Vec<&Decision>) = decisions
        .iter()
        .filter(|d| d.status == DecisionStatus::Active)
        .partition(|d| d.kind == DecisionKind::Skill);
    // What holds everywhere comes first: constraints, and what the user pinned.
    active.sort_by(|a, b| {
        everywhere(b)
            .cmp(&everywhere(a))
            .then(rank(a.kind).cmp(&rank(b.kind)))
            .then(b.updated.cmp(&a.updated))
            .then(b.id.cmp(&a.id))
    });
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    let mut out = String::new();
    if active.is_empty() {
        if skills.is_empty() {
            out.push_str(&format!(
                "Valkyrie keeps project decisions for {name}; none are recorded yet.\n"
            ));
        }
    } else {
        out.push_str(&format!(
            "Project decisions for {name}: notes the user accepted, each with its date. \
             They explain past reasoning. What the user asks in this session overrides \
             them: if it conflicts with one, mention that in a line, do what's asked, and \
             propose a replacement with `{valk} decide --supersedes <id>`. Constraints and \
             the ones the user pinned are in full; the rest are titles. Read the ones that \
             bear on your task with \
             `{valk} decisions show <id>` (MCP `get_decision`), or search them all with \
             `{valk} decisions search <words>` (MCP `search_decisions`).\n\n"
        ));
        let footer_room = propose.len() + 120;
        let budget = budget + path_room(&out, valk) + path_room(&propose, valk);
        // An index (ADR-0014 §1): every decision gets its title, and only what
        // holds everywhere its body, in rank order, from what the titles leave;
        // once one has to go, the rest go too.
        let titles: Vec<String> = active.iter().map(|d| entry(d, now, false)).collect();
        let mut rest: usize = titles.iter().map(String::len).sum();
        let mut bodies = true;
        let mut shown = 0;
        for (d, title) in active.iter().zip(&titles) {
            rest -= title.len();
            let full = entry(d, now, true);
            let fits = out.len() + full.len() + rest + footer_room <= budget;
            let body = everywhere(d) && bodies && fits;
            if everywhere(d) && !body {
                bodies = false;
            }
            // A title is all of a decision without a body.
            let whole = body || full == *title;
            let line = if body { full } else { title.clone() };
            if out.len() + line.len() + footer_room > budget {
                break;
            }
            out.push_str(&line);
            if whole {
                seen.whole.push(d.id);
            } else {
                seen.titles.push(d.id);
            }
            shown += 1;
        }
        if !bodies {
            out.push_str(&format!(
                "(Bodies left out to fit: `{valk} decisions show <id>` prints one.)\n"
            ));
        }
        if shown < active.len() {
            out.push_str(&format!(
                "({} more not shown; `{valk} decisions` lists them all.)\n",
                active.len() - shown
            ));
        }
        out.push('\n');
    }
    out.push_str(&index(&skills, valk));
    out.push_str(&propose);
    out.push('\n');
    (out, seen)
}

/// The session-start block for a `Lean` profile (backlog #453): that Valkyrie
/// is there and merging is the user's, the user's habits, what holds everywhere
/// in `root` (its constraints and what the user pinned, in full, up to
/// `budget`), and how to search for the rest. No titles of the other
/// decisions, no backlog or wrap-up instructions, no skills index: what an
/// assistant needs, without being steered as a coding agent is.
pub fn lean(
    root: &Path,
    user: &[Decision],
    decisions: &[Decision],
    budget: usize,
    valk: &str,
) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut out = String::from(
        "This session runs in Valkyrie. Never ship, accept or merge on your own, and don't \
         push to the default branch: those are the user's.\n\n",
    );
    out.push_str(&habits(user, valk));
    let mut held: Vec<&Decision> = decisions
        .iter()
        .filter(|d| d.status == DecisionStatus::Active && everywhere(d))
        .collect();
    held.sort_by(|a, b| {
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then(b.updated.cmp(&a.updated))
            .then(b.id.cmp(&a.id))
    });
    let footer = format!(
        "What else the user accepted is searchable when it bears on what you're asked: \
         `{valk} decisions search <words>`. To recall a past conversation (what the user \
         asked and what the agent answered, in any folder): `{valk} search <words>`.\n"
    );
    if !held.is_empty() {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string());
        out.push_str(&format!(
            "What the user accepted for {name}, each with its date (what they ask now \
             comes first):\n"
        ));
        let budget = budget + path_room(&out, valk) + path_room(&footer, valk);
        let mut left = 0;
        for d in &held {
            let line = entry(d, now, true);
            if out.len() + line.len() + footer.len() > budget {
                left += 1;
                continue;
            }
            out.push_str(&line);
        }
        if left > 0 {
            out.push_str(&format!("({left} more: `{valk} decisions`.)\n"));
        }
        out.push('\n');
    }
    out.push_str(&footer);
    out
}

/// Whether a decision's body goes in every block: a constraint, or pinned.
fn everywhere(d: &Decision) -> bool {
    match d.kind {
        DecisionKind::Constraint => true,
        DecisionKind::Skill | DecisionKind::Policy => false,
        _ => d.pinned,
    }
}

/// Most of the user's habits listed; they're few, and each is a title.
pub const MAX_HABITS: usize = 10;

/// The user's active habits (ADR-0016 §1), which hold in every project: a title a
/// line, put before a project's block. Empty when there are none.
pub fn habits(user: &[Decision], valk: &str) -> String {
    let mut active: Vec<&Decision> = user
        .iter()
        .filter(|d| d.status == DecisionStatus::Active)
        .collect();
    if active.is_empty() {
        return String::new();
    }
    active.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
    let mut out = format!(
        "The user's habits, which hold in every project (`{valk} decisions --user show <id>` \
         prints one):\n"
    );
    for d in active.iter().take(MAX_HABITS) {
        out.push_str(&format!("- #{} [{}] {}\n", d.id, d.kind.as_str(), d.title));
    }
    out.push('\n');
    out
}

/// One line per skill, newest first, cut to [`SKILL_BUDGET`].
fn index(skills: &[&Decision], valk: &str) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut skills = skills.to_vec();
    skills.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
    let mut out = format!(
        "Skills for this project, procedures the user approved. Before doing what one \
         covers, read it with `{valk} decisions show <id>`:\n"
    );
    // Room for the line saying how many more there are.
    let footer_room = valk.len() + 40;
    let mut shown = 0;
    for d in &skills {
        let line = format!("- #{} {}\n", d.id, d.title);
        if out.len() + line.len() + footer_room > SKILL_BUDGET {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }
    if shown < skills.len() {
        out.push_str(&format!(
            "({} more: `{valk} decisions`.)\n",
            skills.len() - shown
        ));
    }
    out.push('\n');
    out
}

fn entry(d: &Decision, now: u64, with_body: bool) -> String {
    let mut line = format!("- {}", crate::stale::head(d));
    if crate::stale::past_review(d, now) {
        line.push_str(" (may be out of date)");
    }
    let body = crate::file::one_line(&d.body);
    // A policy's body is settings for the hooks, not something to follow by reading.
    if with_body && d.kind != DecisionKind::Policy && !body.is_empty() {
        line.push_str(": ");
        if body.chars().count() > MAX_SHOWN_BODY {
            line.extend(body.chars().take(MAX_SHOWN_BODY));
            line.push('…');
        } else {
            line.push_str(&body);
        }
    }
    line.push('\n');
    line
}

/// A hook's output carrying `text` as added context for `event` (`SessionStart`,
/// `UserPromptSubmit`): the same for Claude Code and Codex.
pub fn hook_output(event: &str, text: &str) -> String {
    format!(
        "{{\"hookSpecificOutput\":{{\"hookEventName\":{},\"additionalContext\":{}}}}}",
        serde_json_lite(event),
        serde_json_lite(text)
    )
}

/// A JSON string literal, without pulling serde_json into the store.
fn serde_json_lite(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::path::PathBuf;
    use valkyrie_proto::Provenance;

    fn d(id: u32, kind: DecisionKind, status: DecisionStatus, updated: u64) -> Decision {
        Decision {
            id,
            project: PathBuf::from("/r/app"),
            title: format!("Title {id}"),
            body: format!("Body {id}"),
            kind,
            status,
            created: 0,
            updated,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: Provenance::default(),
            fresh: Default::default(),
        }
    }

    #[test]
    fn pi_s_intro_points_at_its_skill_and_the_boundary() {
        let text = pi_intro(Path::new("/r/app"), "valk");
        assert!(
            text.contains("decisions, backlog and docs for app"),
            "{text}"
        );
        assert!(text.contains("`valkyrie` skill"), "{text}");
        assert!(text.contains("merging is the user's review"), "{text}");
        let skill = skill_file("valk");
        assert!(skill.starts_with("---\nname: valkyrie\n"));
        assert!(skill.contains("`valk decisions show <id>`"));
        assert!(skill.contains("todo add -k"));
    }

    #[test]
    fn lean_keeps_the_boundary_habits_and_what_holds_everywhere_only() {
        use DecisionKind::*;
        use DecisionStatus::*;
        let mut pinned = d(3, Gotcha, Active, 5);
        pinned.pinned = true;
        let project = [
            d(1, Decision, Active, 10),
            d(2, Constraint, Active, 1),
            pinned,
            d(4, Skill, Active, 9),
            d(5, Constraint, Proposed, 99),
        ];
        let mut habit = d(7, Policy, Active, 1);
        habit.title = "Ship finished work as a pull request".into();
        let text = lean(Path::new("/r/app"), &[habit], &project, BUDGET, "valk");
        assert!(text.contains("Never ship, accept or merge"), "{text}");
        assert!(text.contains("#7 [policy] Ship finished work"), "{text}");
        assert!(
            text.contains("- #2 [constraint, 1970-01-01] Title 2: Body 2"),
            "{text}"
        );
        assert!(
            text.contains("- #3 [gotcha") && text.contains("Title 3: Body 3"),
            "{text}"
        );
        // No title index, no skills, nothing proposed, no backlog or wrap-up text.
        for gone in ["#1 ", "#4 ", "#5 ", "todo add", "valk wrap", "doc write"] {
            assert!(!text.contains(gone), "{gone:?} in {text}");
        }
        assert!(text.contains("`valk decisions search <words>`"), "{text}");
        // Recall is the search over every folder's sessions, not one repo's failures (#480).
        assert!(text.contains("`valk search <words>`"), "{text}");
        assert!(!text.contains("sessions search"), "{text}");
        // Nothing recorded anywhere: the boundary and how to search, still.
        let bare = lean(Path::new("/home/u/assistant"), &[], &[], BUDGET, "valk");
        assert!(bare.contains("Never ship") && bare.contains("decisions search"));
        assert!(!bare.contains("What the user accepted"), "{bare}");
        // Over budget, the rest is counted rather than cut mid-way.
        let tight = lean(Path::new("/r/app"), &[], &project, 330, "valk");
        assert!(tight.contains("more: `valk decisions`"), "{tight}");
    }

    #[test]
    fn only_active_decisions_are_shown_constraints_first_then_newest() {
        use DecisionKind::*;
        use DecisionStatus::*;
        let all = [
            d(1, Decision, Active, 10),
            d(2, Constraint, Active, 1),
            d(3, Decision, Active, 20),
            d(4, Constraint, Proposed, 99),
            d(5, Gotcha, Superseded, 99),
        ];
        let text = block(Path::new("/r/app"), &all, BUDGET, "valk");
        let order: Vec<usize> = ["#2 ", "#3 ", "#1 "]
            .iter()
            .map(|id| text.find(id).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{text}");
        assert!(!text.contains("#4 ") && !text.contains("#5 "));
        assert!(text.contains("- #2 [constraint, 1970-01-01] Title 2: Body 2"));
        assert!(text.contains("valk decide"));
    }

    #[test]
    fn decisions_read_as_dated_past_reasoning_the_users_request_overrides() {
        use DecisionKind::*;
        use DecisionStatus::*;
        let mut old = d(1, Constraint, Active, 1);
        // Accepted 2026-11-02, changed since: the accept is the date shown.
        old.fresh.confirmed = 1_793_577_600;
        old.updated = 1_795_000_000;
        let text = block(Path::new("/r/app"), &[old], BUDGET, "valk");
        assert!(
            text.contains("- #1 [constraint, 2026-11-02] Title 1: Body 1"),
            "{text}"
        );
        assert!(text.contains("each with its date"), "{text}");
        assert!(text.contains("overrides them"), "{text}");
        assert!(text.contains("`valk decide --supersedes <id>`"), "{text}");
        // ADR-0027: no telling the agent to follow them, or to raise a conflict
        // instead of doing what the user asked.
        for gone in ["Follow them", "confirmed by the user", "instead of quietly"] {
            assert!(!text.contains(gone), "{gone:?} in {text}");
        }
    }

    #[test]
    fn with_the_skill_loaded_the_block_points_at_it_and_keeps_the_contract() {
        use DecisionKind::*;
        use DecisionStatus::*;
        let all = [d(1, Constraint, Active, 1), d(2, Decision, Active, 2)];
        let full = block(Path::new("/r/app"), &all, BUDGET, "valk");
        let (lean, shown) = laid_out(Path::new("/r/app"), &all, BUDGET, "valk", true);
        // The decisions are the same; only the how-to shrinks.
        assert_eq!(shown.whole, [1]);
        assert_eq!(shown.titles, [2]);
        assert!(
            lean.len() + 2000 < full.len(),
            "{} vs {}",
            lean.len(),
            full.len()
        );
        assert!(lean.contains("`valkyrie` skill"), "{lean}");
        for kept in [
            "`valk todo add`",
            "`valk wrap`",
            "never ship, accept or merge",
        ] {
            assert!(lean.contains(kept), "{kept:?} missing from {lean}");
        }
        for gone in ["valk pane", "valk doc write", "todo take N --pr"] {
            assert!(!lean.contains(gone), "{gone:?} in {lean}");
        }
        // The skill itself still has all of it.
        let skill = skill_file("valk");
        assert!(skill.contains("valk pane") && skill.contains("todo take N --pr"));
        // How work of several pull requests is filed (backlog #570).
        assert!(skill.contains("valk todo add --parent N") && skill.contains("Done when:"));
    }

    #[test]
    fn the_budget_holds_and_says_what_it_left_out() {
        let mut many: Vec<Decision> = (1..=200)
            .map(|i| d(i, DecisionKind::Decision, DecisionStatus::Active, 0))
            .collect();
        many[0].body = "x".repeat(5000);
        let text = block(Path::new("/r/app"), &many, BUDGET, "valk");
        assert!(text.len() <= BUDGET, "{}", text.len());
        assert!(text.contains("more not shown"));
        assert!(text.contains("valk decide"));
    }

    /// Backlog #595: a long path to `valk` cost constraints their bodies.
    #[test]
    fn the_length_of_valk_s_path_changes_nothing_the_block_shows() {
        let mut all: Vec<Decision> = (1..=20)
            .map(|i| d(i, DecisionKind::Constraint, DecisionStatus::Active, 0))
            .collect();
        for x in &mut all {
            x.body = "z".repeat(490);
        }
        let long = format!("/home/u/{}/target/debug/valk", "w".repeat(200));
        let root = Path::new("/r/app");
        for skill in [false, true] {
            let (short_text, short) = laid_out(root, &all, BUDGET, "valk", skill);
            let (long_text, shown) = laid_out(root, &all, BUDGET, &long, skill);
            assert!(!short.whole.is_empty() && !short.titles.is_empty());
            assert_eq!(shown, short);
            assert_eq!(long_text.replace(&long, "valk"), short_text);
        }
        assert_eq!(
            lean(root, &[], &all, BUDGET, &long).replace(&long, "valk"),
            lean(root, &[], &all, BUDGET, "valk")
        );
    }

    #[test]
    fn a_decision_past_its_review_date_is_marked_in_the_block() {
        let day = 86_400;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let old = d(
            1,
            DecisionKind::Decision,
            DecisionStatus::Active,
            now - 61 * day,
        );
        let fresh = d(
            2,
            DecisionKind::Decision,
            DecisionStatus::Active,
            now - 59 * day,
        );
        let mut pinned = d(
            3,
            DecisionKind::Decision,
            DecisionStatus::Active,
            now - 61 * day,
        );
        pinned.pinned = true;
        let text = block(Path::new("/r/app"), &[old, fresh, pinned], BUDGET, "valk");
        let line = |id: u32| {
            text.lines()
                .find(|l| l.starts_with(&format!("- #{id} [")))
                .unwrap()
                .to_owned()
        };
        assert!(line(1).ends_with("Title 1 (may be out of date)"), "{text}");
        assert!(!line(2).contains("out of date"), "{text}");
        assert!(!line(3).contains("out of date"), "{text}");
    }

    #[test]
    fn only_constraints_and_pins_get_bodies_and_every_decision_its_title() {
        use DecisionKind as K;
        let kinds = [K::Constraint, K::Gotcha, K::Decision];
        let mut all: Vec<Decision> = (1..=12)
            .map(|i| d(i, kinds[i as usize % 3], DecisionStatus::Active, 0))
            .collect();
        all.push(d(13, K::Pattern, DecisionStatus::Active, 0));
        all[12].pinned = true;
        // Size the five bodies from what the fixed text (header, titles, how to
        // propose) leaves of the budget, filling half of it, so the test doesn't
        // break each time that text grows.
        for x in &mut all {
            x.body.clear();
        }
        let fixed = block(Path::new("/r/app"), &all, BUDGET, "valk").len();
        let room = BUDGET.saturating_sub(fixed);
        let size = (room / 2 / 5).min(MAX_SHOWN_BODY);
        assert!(
            size >= 100,
            "the fixed text leaves {room} bytes for five bodies"
        );
        for x in &mut all {
            x.body = "y".repeat(size);
        }
        let (text, shown) = laid_out(Path::new("/r/app"), &all, BUDGET, "valk", false);
        assert!(text.len() <= BUDGET, "{}", text.len());
        for i in 1..=13 {
            assert!(text.contains(&format!("- #{i} [")), "#{i} missing:\n{text}");
        }
        // Constraints (3, 6, 9, 12) and the pinned pattern in full, first.
        let mut whole = shown.whole.clone();
        whole.sort();
        assert_eq!(whole, [3, 6, 9, 12, 13]);
        assert!(text.find("Title 13: yyy").unwrap() < text.find("Title 1\n").unwrap());
        assert!(text.contains("- #1 [gotcha] Title 1\n"), "{text}");
        assert!(!text.contains("Bodies left out") && !text.contains("more not shown"));
        assert!(text.contains("valk decisions show <id>"));
        for id in &shown.titles {
            assert!(text.contains(&format!("Title {id}\n")), "#{id}");
        }
    }

    #[test]
    fn too_many_pins_lose_their_bodies_in_rank_order_and_say_so() {
        let mut all: Vec<Decision> = (1..=20)
            .map(|i| d(i, DecisionKind::Decision, DecisionStatus::Active, 0))
            .collect();
        for x in &mut all {
            x.pinned = true;
            x.body = "z".repeat(490);
        }
        let (text, shown) = laid_out(Path::new("/r/app"), &all, BUDGET, "valk", false);
        assert!(text.len() <= BUDGET, "{}", text.len());
        assert!(!shown.whole.is_empty() && !shown.titles.is_empty());
        assert_eq!(shown.whole.len() + shown.titles.len(), 20);
        assert!(text.contains("Bodies left out"));
    }

    #[test]
    fn a_decision_without_a_body_is_whole_as_a_title() {
        let mut x = d(1, DecisionKind::Gotcha, DecisionStatus::Active, 0);
        x.body.clear();
        let (_, shown) = laid_out(Path::new("/r/app"), &[x], BUDGET, "valk", false);
        assert_eq!(shown.whole, [1]);
    }

    #[test]
    fn skills_are_an_index_not_bodies() {
        use DecisionKind::*;
        use DecisionStatus::*;
        let mut all = vec![
            d(1, Decision, Active, 10),
            d(2, Skill, Active, 5),
            d(3, Skill, Proposed, 99),
        ];
        all[1].title = "Verify a TUI change against an isolated daemon".into();
        all[1].body = "1. Build.\n2. Run.".into();
        let text = block(Path::new("/r/app"), &all, BUDGET, "valk");
        assert!(
            text.contains("- #2 Verify a TUI change against an isolated daemon\n"),
            "{text}"
        );
        assert!(
            !text.contains("[skill]") && !text.contains("1. Build."),
            "{text}"
        );
        assert!(!text.contains("#3 "));
        assert!(text.find("#1 [decision").unwrap() < text.find("Skills for").unwrap());

        let many: Vec<valkyrie_proto::Decision> =
            (1..=100).map(|i| d(i, Skill, Active, i as u64)).collect();
        let text = block(Path::new("/r/app"), &many, BUDGET, "valk");
        let skills = &text[text.find("Skills for").unwrap()..text.find("When you and").unwrap()];
        assert!(skills.len() <= SKILL_BUDGET && skills.contains("more: `valk decisions`"));
        // Newest first.
        assert!(skills.contains("- #100 ") && !skills.contains("- #1 "));
    }

    #[test]
    fn valkyrie_bugs_go_upstream_scrubbed_and_approved() {
        let text = upstream(Path::new("/r/app"), "valk");
        assert!(text.starts_with("\n\nA bug in Valkyrie itself"));
        assert!(text.contains("`gh issue create -R bjschnell/Valkyrie"));
        assert!(text.contains("`valk --version`"));
        assert!(text.contains("home paths") && text.contains("tokens"));
        assert!(text.contains("only once they've said yes"));
        assert!(!text.contains("{repo}") && !text.contains("{valk}"));
    }

    #[test]
    fn valkyries_own_repo_keeps_its_bugs_on_the_backlog() {
        let repo = std::env::temp_dir().join(format!("valk-inject-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(
            repo.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/bjschnell/Valkyrie.git\n",
        )
        .unwrap();
        assert_eq!(upstream(&repo, "valk"), "");
        assert_eq!(upstream(&crate::project::user(), "valk"), "");
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn an_empty_project_still_learns_how_to_propose() {
        let text = block(Path::new("/r/app"), &[], BUDGET, "/opt/v/valk");
        assert!(text.contains("none are recorded yet"));
        assert!(text.contains("`/opt/v/valk decide --kind"));
        assert!(text.contains("`/opt/v/valk pane --help`"));
    }

    #[test]
    fn hook_output_is_valid_json() {
        let out = hook_output("SessionStart", "a \"q\"\n\tb\\ \u{1}");
        assert_eq!(
            out,
            r#"{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"a \"q\"\n\tb\\ \u0001"}}"#
        );
    }

    #[test]
    fn the_users_habits_are_listed_by_title_apart_from_the_project() {
        assert_eq!(habits(&[], "valk"), "");
        let mut habit = d(1, DecisionKind::Policy, DecisionStatus::Active, 1);
        habit.title = "Ship finished work as a pull request".into();
        habit.body = "template: ship\nuntil: pr".into();
        let proposed = d(2, DecisionKind::Policy, DecisionStatus::Proposed, 2);
        let text = habits(&[habit, proposed], "valk");
        assert!(!text.contains("#2"));
        assert!(text.starts_with("The user's habits, which hold in every project"));
        assert!(text.contains("- #1 [policy] Ship finished work as a pull request\n"));
        assert!(!text.contains("until"));
    }
}
