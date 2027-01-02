//! The live work classifier (backlog #355, doc 14 phase 2): where a session's work
//! is, from what the daemon can check (the last turn end's git read, the PR poll,
//! the backlog item, the plan docs it wrote, its last reply), set against what
//! its agent said in its wrap-up (`valk wrap`). The facts set the stage. Where the
//! wrap-up says otherwise, a mark says so ("⚠ no PR found") beside the agent's own
//! words, which are never rewritten, but for a merge it asks of you while the pull
//! request is reviewed (backlog #571) or its checks run (#592), which waits. A plan
//! it leaves out that still needs your approval is added to what it asks (#796).
//! With no wrap-up, the facts fill in.
//!
//! The rules are the away digest's `Outcome` reasoning (`digest::classify`) in
//! doc 14's stages, plus two: a reply ending on a question is "asked you", and a
//! plan doc with no approving comment is the user's to approve. Pure: the daemon
//! gathers the facts, this decides.

use valkyrie_proto::{
    CloseOut, Item, ItemStatus, PieceReview, SessionWork, Stage, Work, WorkSide, Wrap, flow, order,
};

/// A pull request as last read: at a turn end, or by the PR poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrSeen {
    /// Looked for, and there's none on the branch.
    None,
    Open {
        url: String,
        /// Some check failed.
        red: bool,
        /// GitHub says it conflicts with its base.
        conflicts: bool,
        /// Every check passed and it merges cleanly: the user's to merge.
        green: bool,
    },
    Merged {
        url: String,
    },
    Closed {
        url: String,
    },
}

/// What the daemon keeps about a session's work between reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The last turn end's work state: `clean`, `uncommitted`, `unpushed`,
    /// `no-pr`, `pr-red`. `None` before one was read, or outside git.
    pub work: Option<String>,
    /// The branch that read was on.
    pub branch: Option<String>,
    /// The pull request, as last read. `None`: not known (never read, or `gh`
    /// couldn't say).
    pub pr: Option<PrSeen>,
    /// The question the last turn ended on.
    pub question: Option<String>,
    /// When the user last typed a prompt (ms): a plan written before it was
    /// already answered in the chat.
    pub prompt_ms: u64,
    /// The reviews of its repository's pull requests (backlog #571), by number, and
    /// what GitHub refuses to merge (backlog #816) as ones that hold.
    pub reviews: Vec<(u32, PieceReview)>,
    /// Its repository's pull requests whose checks haven't been read as done
    /// (`flow::unchecked`, backlog #592), by number.
    pub unchecked: Vec<u32>,
}

impl Facts {
    /// Its own open pull request's number.
    fn own(&self) -> Option<u32> {
        match &self.pr {
            Some(PrSeen::Open { url, .. }) => flow::pr_number(url),
            _ => None,
        }
    }

    /// The pull requests nobody is asked to merge yet.
    fn held(&self) -> Vec<u32> {
        let reviews = self.reviews.iter().filter(|(_, r)| r.holds);
        let mut held: Vec<u32> = reviews.map(|(n, _)| *n).collect();
        held.extend(&self.unchecked);
        held
    }

    /// What the first merge in `you` that has to wait waits for.
    fn waits_on(&self, you: &[String]) -> Option<String> {
        let (own, held) = (self.own(), self.held());
        let ask = you.iter().find(|y| flow::merge_waits(y, own, &held))?;
        let asked = |n: u32| flow::names(ask, n) || flow::merge_waits(ask, own, &[n]);
        let ci = self.unchecked.iter().find(|n| asked(**n));
        ci.map(|n| format!("CI · PR #{n}")).or_else(|| {
            let review = self.reviews.iter().find(|(n, r)| r.holds && asked(*n));
            review.map(|(_, r)| r.note.clone())
        })
    }

    /// What `you` asks, less the merges that wait, the rest saying how a review went.
    fn reviewed(&self, you: Vec<String>) -> Vec<String> {
        let (own, held) = (self.own(), self.held());
        you.into_iter()
            .filter(|y| !flow::merge_waits(y, own, &held))
            .map(|y| {
                let done = self.reviews.iter().find(|(n, r)| {
                    !r.holds && flow::merge_waits(&y, own, &[*n]) && !y.contains(&r.note)
                });
                match done {
                    Some((_, r)) => format!("{y} ({})", r.note),
                    None => y,
                }
            })
            .collect()
    }
}

/// A plan doc the session wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub id: u32,
    /// When an agent last wrote or revised it (ms).
    pub at_ms: u64,
    /// A comment on it approves it ("lgtm", "go", "sounds good").
    pub approved: bool,
    /// The item its session was on when it wrote it.
    pub item: Option<u32>,
}

/// Most pieces one approved plan accepts on its own (backlog #364): past it they
/// come in as proposals, so a runaway breakdown can't fill the board.
pub const PLAN_PIECES: usize = 8;

/// The approved plan that accepts a piece its session files under `parent`
/// (backlog #364, doc 15 G1), if one does. `plans` are the ones the filing
/// session wrote; `on` is the item that session is on now, which stands for the
/// plan's item when the plan was written before there was one. The user
/// approves once, on the plan, so ADR-0007 holds: the parent must be one they
/// accepted, and a plan accepts at most `PLAN_PIECES`. Side finds (no parent,
/// another parent) stay proposals.
pub fn accepted_via(plans: &[Plan], parent: u32, on: Option<u32>, items: &[Item]) -> Option<u32> {
    let p = items.iter().find(|i| i.id == parent)?;
    if p.status != ItemStatus::Open {
        return None;
    }
    let mut approved: Vec<_> = plans.iter().filter(|p| p.approved).collect();
    approved.sort_by_key(|p| std::cmp::Reverse(p.at_ms));
    approved
        .into_iter()
        .find(|plan| {
            plan.item.or(on) == Some(parent)
                && items.iter().filter(|i| i.via_plan == Some(plan.id)).count() < PLAN_PIECES
        })
        .map(|plan| plan.id)
}

/// One kind of contradiction between a wrap-up and the facts, as logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mark {
    /// Says merge-ready, CI is red.
    ReadyButRed,
    /// Says merge-ready, the PR conflicts with its base.
    ReadyButConflicts,
    /// Says it's in a PR or ready to review, and there's no PR.
    NoPr,
    /// Says done with nothing left, with uncommitted changes.
    Uncommitted,
    /// Says done with nothing left, with commits not pushed.
    Unpushed,
}

impl Mark {
    /// What's shown beside the wrap-up.
    pub fn text(self) -> &'static str {
        match self {
            Self::ReadyButRed => "⚠ says merge-ready, CI red",
            Self::ReadyButConflicts => "⚠ says merge-ready, PR conflicts",
            Self::NoPr => "⚠ no PR found",
            Self::Uncommitted => "⚠ uncommitted changes",
            Self::Unpushed => "⚠ commits not pushed",
        }
    }

    /// Its name in the event log and `valk stats`.
    pub fn key(self) -> &'static str {
        match self {
            Self::ReadyButRed => "ready-but-red",
            Self::ReadyButConflicts => "ready-but-conflicts",
            Self::NoPr => "no-pr",
            Self::Uncommitted => "uncommitted",
            Self::Unpushed => "unpushed",
        }
    }

    pub const ALL: [Mark; 5] = [
        Self::ReadyButRed,
        Self::ReadyButConflicts,
        Self::NoPr,
        Self::Uncommitted,
        Self::Unpushed,
    ];

    pub fn parse_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == s)
    }
}

/// What the classifier decided: the wire's `Work`, and the marks as kinds for
/// the log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    pub work: Option<Work>,
    pub marks: Vec<Mark>,
}

/// What the facts alone say.
#[derive(Debug, Default)]
struct Read {
    stage: Option<Stage>,
    side: Option<WorkSide>,
    you: Vec<String>,
    /// The plan doc waiting on the user's approval.
    plan: Option<u32>,
    /// The row's text without a wrap-up.
    said: Option<String>,
    /// The stage is a fact (a PR's state, the item shipped), not a guess: it
    /// beats the wrap-up's.
    firm: bool,
}

/// `PR #12` from its URL.
pub fn pr_label(url: &str) -> String {
    crate::digest::pr_label(url)
}

/// What's asked of the user for plan doc `id`.
fn approve_plan(id: u32) -> String {
    format!("approve plan (doc {id})")
}

/// Whether a wrap-up's `you` already asks about plan doc `id`: it names the doc,
/// or no doc and it's the plan to approve or review.
fn asks_plan(you: &str, id: u32) -> bool {
    match crate::moves::doc_in(you) {
        Some(doc) => doc == id,
        None => {
            let lower = you.trim_start().to_lowercase();
            (lower.starts_with("approve") || lower.starts_with("review")) && lower.contains("plan")
        }
    }
}

fn read(facts: &Facts, item: Option<&Item>, plans: &[Plan]) -> Read {
    let mut r = Read::default();
    let pr = facts.pr.as_ref();
    let item_pr = item.and_then(|i| i.pr.as_deref());
    if let Some(item) = item.filter(|i| i.status == ItemStatus::Shipped) {
        r.stage = Some(Stage::Shipped);
        r.firm = true;
        r.said = Some(format!("#{} shipped", item.number));
    } else if let Some(url) = match pr {
        Some(PrSeen::Merged { url }) => Some(url.as_str()),
        _ => item.filter(|i| i.pr_merged).and(item_pr),
    } {
        r.stage = Some(Stage::Merged);
        r.firm = true;
        r.said = Some(format!("{} merged", pr_label(url)));
    } else if let Some(url) = match pr {
        Some(PrSeen::Closed { url }) => Some(url.as_str()),
        _ => item.filter(|i| i.pr_closed).and(item_pr),
    } {
        r.side = Some(WorkSide::Parked);
        r.firm = true;
        r.said = Some(format!("parked: {} closed unmerged", pr_label(url)));
    } else if let Some(PrSeen::Open {
        url,
        red,
        conflicts,
        green,
    }) = pr
    {
        let label = pr_label(url);
        r.firm = true;
        if *red {
            r.stage = Some(Stage::InPr);
            r.said = Some(format!("CI red on {label}"));
        } else if *conflicts {
            r.stage = Some(Stage::InPr);
            r.said = Some(format!("{label} conflicts with its base"));
        } else if let Some((_, review)) = facts
            .reviews
            .iter()
            .find(|(n, r)| *green && r.holds && flow::pr_number(url) == Some(*n))
        {
            r.stage = Some(Stage::InPr);
            r.said = Some(format!("waiting on {}", review.note));
        } else if *green {
            r.stage = Some(Stage::YourReview);
            r.you = facts.reviewed(vec![format!("merge {label}")]);
            r.said = Some(format!("you: {}", r.you.join(", ")));
        } else {
            r.stage = Some(Stage::InPr);
            r.said = Some(format!("waiting on CI · {label}"));
        }
    } else if let Some(short) = match facts.work.as_deref() {
        Some("uncommitted") => Some("uncommitted changes"),
        Some("unpushed") => Some("commits not pushed"),
        Some("no-pr") => Some("pushed, no PR"),
        _ => None,
    } {
        r.stage = Some(Stage::Building);
        r.side = Some(WorkSide::Stalled);
        r.said = Some(format!("stalled: {short}"));
    }
    // A plan waiting on the user, written or revised since their last prompt: one
    // they answered in the chat isn't waiting.
    if r.stage.is_none()
        && r.side.is_none()
        && let Some(plan) = plans
            .iter()
            .filter(|p| p.at_ms >= facts.prompt_ms && !p.approved)
            .max_by_key(|p| p.at_ms)
    {
        r.stage = Some(Stage::Planning);
        r.plan = Some(plan.id);
        let you = approve_plan(plan.id);
        r.said = Some(format!("you: {you}"));
        r.you.push(you);
    }
    if let Some(q) = &facts.question {
        r.side = Some(WorkSide::AskedYou);
        r.you.insert(0, format!("answer: {q}"));
        r.said = Some(match r.said.take() {
            Some(s) => format!("asked you: {q} · {s}"),
            None => format!("asked you: {q}"),
        });
    }
    r
}

/// Whether there's anything to stage: an item, a pull request, a branch with work
/// short of shipping, or a plan. Without one, an ad-hoc session only says it
/// asked you (doc 14: "if we truly have nothing to go off").
fn tracked(facts: &Facts, item: Option<&Item>, plans: &[Plan]) -> bool {
    item.is_some()
        || matches!(
            facts.pr,
            Some(PrSeen::Open { .. } | PrSeen::Merged { .. } | PrSeen::Closed { .. })
        )
        || matches!(
            facts.work.as_deref(),
            Some("uncommitted" | "unpushed" | "no-pr" | "pr-red")
        )
        || !plans.is_empty()
}

/// The wrap-up says the PR is ready to merge.
fn says_ready(wrap: &Wrap) -> bool {
    wrap.stage == Some(Stage::YourReview)
        || wrap
            .you
            .iter()
            .any(|y| y.trim_start().to_lowercase().starts_with("merge"))
}

/// The wrap-up says it's done with nothing left.
fn says_done(wrap: &Wrap) -> bool {
    wrap.left.is_empty()
        && !matches!(
            wrap.stage,
            Some(Stage::Shaping | Stage::Planning | Stage::Building | Stage::Verifying)
        )
}

/// Where the facts contradict the wrap-up.
fn check(facts: &Facts, wrap: &Wrap) -> Vec<Mark> {
    let mut marks = Vec::new();
    let ready = says_ready(wrap);
    if let Some(PrSeen::Open { red, conflicts, .. }) = &facts.pr
        && ready
    {
        if *red {
            marks.push(Mark::ReadyButRed);
        } else if *conflicts {
            marks.push(Mark::ReadyButConflicts);
        }
    }
    let says_pr = ready || matches!(wrap.stage, Some(Stage::InPr | Stage::YourReview));
    if says_pr && (facts.pr == Some(PrSeen::None) || facts.work.as_deref() == Some("no-pr")) {
        marks.push(Mark::NoPr);
    }
    if says_done(wrap) {
        match facts.work.as_deref() {
            Some("uncommitted") => marks.push(Mark::Uncommitted),
            Some("unpushed") => marks.push(Mark::Unpushed),
            _ => {}
        }
    }
    marks
}

/// Where a session's work is. `wrap` is its wrap-up while it still stands (no
/// turn began since). `None` in `work` when there's nothing to say: the row keeps
/// its summary.
pub fn classify(
    facts: &Facts,
    item: Option<&Item>,
    plans: &[Plan],
    wrap: Option<&Wrap>,
) -> Verdict {
    let full = tracked(facts, item, plans) || wrap.is_some_and(|w| w.stage.is_some());
    let mut r = read(facts, item, plans);
    if !full {
        // Only "asked you" for work with nothing to stage.
        r = Read {
            side: r.side.filter(|s| *s == WorkSide::AskedYou),
            you: if r.side == Some(WorkSide::AskedYou) {
                r.you.into_iter().take(1).collect()
            } else {
                Vec::new()
            },
            said: facts.question.as_ref().map(|q| format!("asked you: {q}")),
            ..Read::default()
        };
    }
    let Some(wrap) = wrap.filter(|w| !w.was) else {
        let work = r.said.map(|line| Work {
            stage: r.stage,
            side: r.side,
            you: r.you,
            marks: Vec::new(),
            line,
            close: None,
        });
        return Verdict {
            work,
            marks: Vec::new(),
        };
    };
    let marks = check(facts, wrap);
    let waits = facts.waits_on(&wrap.you);
    let mut wrap = Wrap {
        you: facts.reviewed(wrap.you.clone()),
        ..wrap.clone()
    };
    let asked = !wrap.you.is_empty();
    if let Some(id) = r.plan
        && !wrap.you.iter().any(|y| asks_plan(y, id))
    {
        wrap.you.push(approve_plan(id));
    }
    // A merge, a ship or a close since the wrap-up moves the stage: the wrap-up
    // is from before it.
    let moved = r.firm
        && (matches!(r.stage, Some(Stage::Merged | Stage::Shipped))
            || r.side == Some(WorkSide::Parked))
        && (r.stage != wrap.stage || r.side.is_some());
    let stage = if r.firm {
        r.stage
    } else {
        wrap.stage.or(r.stage)
    };
    let side = r.side.filter(|s| *s != WorkSide::AskedYou || !asked);
    let mut line = if moved {
        format!(
            "{} · was: {}",
            r.said.clone().unwrap_or_default(),
            wrap.line()
        )
    } else {
        wrap.line()
    };
    if let Some(on) = waits {
        line = format!("waiting on {on} · {line}");
    }
    for m in &marks {
        line.push_str(" · ");
        line.push_str(m.text());
    }
    let you = if moved { r.you } else { wrap.you };
    Verdict {
        work: Some(Work {
            stage,
            side,
            you,
            marks: marks.iter().map(|m| m.text().to_owned()).collect(),
            line,
            close: None,
        }),
        marks,
    }
}

/// Most item numbers a close-out line names before "+N".
const LEFT_NAMED: usize = 3;

/// What a session's row says once its chain is all shipped and its work clean
/// (backlog #362).
pub const CLEAR_LINE: &str = "all clear · close?";

/// Adds the close-out (backlog #362, doc 15 G3) to a session's classified
/// `work`: its chain (`chain`, from `valkyrie_proto::session_work` over `items`
/// on daemon `boot`) set against the facts. Offered only to a session on an
/// item, whose last read found its work clean, with no open pull request and
/// nothing on the user. Then it's `all clear · close?` once every item of the
/// chain is shipped or dropped (its own item merged counts), else `2 left: #348
/// #349`. With the chain shipped and something in the way, the line says what,
/// since "#N shipped" alone would hide it.
pub fn close_out(
    facts: &Facts,
    chain: &SessionWork,
    items: &[Item],
    boot: u64,
    work: Option<Work>,
) -> Option<Work> {
    let Some(own) = chain.item else {
        return work;
    };
    let own_done = own.closed() || own.pr_merged || matches!(facts.pr, Some(PrSeen::Merged { .. }));
    let mut left = chain.left_items();
    if !own_done {
        left.insert(0, own);
    }
    let mut why: Vec<String> = Vec::new();
    match facts.work.as_deref() {
        Some("uncommitted") => why.push("uncommitted changes".into()),
        Some("unpushed") => why.push("commits not pushed".into()),
        Some("no-pr") => why.push("pushed, no PR".into()),
        Some(_) => {}
        // Not read yet, or outside git: nothing to judge it clean by.
        None => return work,
    }
    if let Some(PrSeen::Open { url, .. }) = &facts.pr {
        why.push(format!("{} open", pr_label(url)));
    }
    let on_you = facts.question.is_some() || work.as_ref().is_some_and(|w| !w.you.is_empty());
    if !why.is_empty() || on_you {
        if !left.is_empty() || why.is_empty() {
            return work;
        }
        let mut w = work.unwrap_or_else(|| Work {
            stage: Some(Stage::Shipped),
            line: format!("#{} shipped", own.number),
            ..Work::default()
        });
        let missing: Vec<String> = why.into_iter().filter(|y| !w.line.contains(y)).collect();
        if !missing.is_empty() {
            w.line
                .push_str(&format!(" · in the way: {}", missing.join(", ")));
        }
        return Some(w);
    }
    let mut w = work.unwrap_or_default();
    // The wrap-up's own tally gives way to the chain's.
    let rest = strip_tally(&w.line);
    if left.is_empty() {
        w.close = Some(CloseOut::Clear);
        w.line = join(CLEAR_LINE, rest);
        return Some(w);
    }
    let ready = |i: &&Item| {
        i.id != own.id
            && i.status == ItemStatus::Open
            && i.waiting_on(items).is_empty()
            && (i.boot != boot || i.sessions.is_empty())
            && (i.pr.is_none() || i.pr_closed)
    };
    let mut free: Vec<&Item> = left.iter().copied().filter(ready).collect();
    free.sort_by(|a, b| order(items)(a, b));
    let mut named: Vec<String> = left
        .iter()
        .take(LEFT_NAMED)
        .map(|i| format!("#{}", i.number))
        .collect();
    if left.len() > LEFT_NAMED {
        named.push(format!("+{}", left.len() - LEFT_NAMED));
    }
    let head = format!("{} left: {}", left.len(), named.join(" "));
    w.close = Some(CloseOut::Left {
        left: left.iter().map(|i| i.number).collect(),
        next: free.first().map(|i| i.number),
        back: (!own_done && own.status == ItemStatus::Open && own.pr.is_none()).then_some(own.id),
    });
    w.line = join(&head, rest);
    Some(w)
}

/// A line without the "all clear" or "2 left" a wrap-up's own line starts with.
fn strip_tally(line: &str) -> &str {
    let mut rest = line;
    if let Some(r) = rest.strip_prefix("all clear") {
        rest = r;
    } else if let Some((n, r)) = rest.split_once(" left")
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
    {
        rest = r;
    }
    rest.trim_start_matches(" · ")
        .trim_start_matches('·')
        .trim()
}

fn join(head: &str, rest: &str) -> String {
    if rest.is_empty() {
        head.to_owned()
    } else {
        format!("{head} · {rest}")
    }
}

/// Phrases a reply ends on when it waits on the user's word without a question
/// mark.
const OFFERS: &[&str] = &[
    "want me to",
    "should i ",
    "shall i ",
    "let me know",
    "tell me",
    "say the word",
    "if you want",
    "if you'd like",
    "whenever you say",
    "your call",
];

/// Longest question kept.
const QUESTION_MAX: usize = 100;

/// The question a reply ends on: its last line, when it asks something or offers
/// to do something on the user's word. `None` when it doesn't.
pub fn trailing_question(reply: &str) -> Option<String> {
    let line = reply
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || "*_#->".contains(c)))
        .rfind(|l| !l.is_empty() && !l.starts_with("```"))?;
    let lower = line.to_lowercase();
    (line.contains('?') || OFFERS.iter().any(|o| lower.contains(o))).then(|| line.replace("**", ""))
}

/// `trailing_question`, on one line and capped, for a row.
pub fn question_line(reply: &str) -> Option<String> {
    let q = trailing_question(reply)?;
    let q = q.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(crate::digest::clip(&q, QUESTION_MAX))
}

/// Words that approve a plan. A comment approves it only when it says nothing
/// else (backlog #407): "great, but split step 3" is feedback, and an approval
/// lets the plan's pieces come in accepted (#364).
const APPROVES: &[&str] = &[
    "lgtm",
    "looks good",
    "look good",
    "looks great",
    "sounds good",
    "sound good",
    "sounds great",
    "go ahead",
    "go for it",
    "approved",
    "approve",
    "ship it",
    "good to go",
    "makes sense",
    "let's do it",
    "lets do it",
    "do it",
    "go",
    "yes",
    "yep",
    "yeah",
    "ok",
    "okay",
    "sure",
    "perfect",
    "great",
    "👍",
    "✅",
];

/// Words an approval can carry without adding anything to it ("yes please",
/// "looks good to me, thanks").
const FILLER: &[&str] = &[
    "please", "to", "me", "thanks", "thank", "you", "ty", "thx", "then", "now", "all", "very",
    "really", "totally", "it", "this", "that", "plan", "from",
];

/// Whether a comment approves the plan it's on: it opens with an approving word,
/// every other word approves too or is filler, and it asks nothing. A change
/// ("but", "one change", "rename …") or a question holds it.
pub fn approves(comment: &str) -> bool {
    let lower = comment.trim().to_lowercase().replace('’', "'");
    if lower.contains('?') {
        return false;
    }
    let spaced = lower.replace('👍', " 👍 ").replace('✅', " ✅ ");
    let words: Vec<&str> = spaced
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || "👍✅".contains(c)))
        .map(|w| w.trim_matches('\''))
        .filter(|w| !w.is_empty())
        .collect();
    let phrases: Vec<Vec<&str>> = APPROVES.iter().map(|a| a.split(' ').collect()).collect();
    let mut rest = &words[..];
    let mut approved = false;
    while let Some(first) = rest.first() {
        if let Some(p) = phrases.iter().find(|p| rest.starts_with(p)) {
            rest = &rest[p.len()..];
            approved = true;
        } else if approved && FILLER.contains(first) {
            rest = &rest[1..];
        } else {
            return false;
        }
    }
    approved
}

/// What the daemon saw of a turn so far, for the Stop hook's nudge (backlog #357):
/// whether the agent wrapped up since the turn's prompt, whether the turn did
/// work (changed files, committed, pushed, or worked a pull request), and whether
/// it waits on a permission prompt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Turn {
    pub wrapped: bool,
    pub worked: bool,
    pub asking: bool,
}

/// The block that asks for a missing wrap-up (doc 14 phase 3).
pub const NUDGE: &str = "Valkyrie: this turn did work but ended without a wrap-up. Run \
`valk wrap --done \"<what got done>\" [--left \"...\"] [--you \"<the user's move>\"] \
[--stage <building|in-pr|your-review|...>]` (MCP `set_wrap`) now, then stop. Don't start \
anything new and don't repeat your last message: the wrap-up is what the user reads on \
your row.";

/// Added to a policy's own block when the turn hasn't wrapped up: that block
/// takes the stop, and the stop after it is never nudged.
pub const NUDGE_TOO: &str = "When that's done, end the turn with `valk wrap` (MCP \
`set_wrap`): what got done, what's left, and the user's move.";

/// Whether a turn's main-thread stop gets the nudge: once (never the stop right
/// after a block, `active`), only for a turn that did work and didn't wrap up,
/// and not when it ended on a question or waits on a permission, which already
/// say what the user's move is.
pub fn nudge(turn: Turn, active: bool, last: Option<&str>) -> bool {
    !active
        && turn.worked
        && !turn.wrapped
        && !turn.asking
        && last.and_then(trailing_question).is_none()
}

/// Whether a shell command is work a wrap-up should report: a commit, a push, or
/// a pull request opened or changed. Reading, building and testing aren't.
pub fn ships(command: &str) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .collect();
    words.windows(2).any(|w| {
        matches!(
            w,
            [
                "git",
                "commit" | "push" | "merge" | "rebase" | "cherry-pick"
            ]
        )
    }) || words.windows(3).any(|w| {
        matches!(
            w,
            [
                "gh",
                "pr",
                "create" | "edit" | "comment" | "ready" | "review" | "close"
            ]
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(status: ItemStatus) -> Item {
        let mut i: Item = serde_json::from_value(serde_json::json!({
            "id": 7, "title": "item", "created": 0, "updated": 0,
        }))
        .unwrap();
        (i.status, i.number) = (status, 355);
        i
    }

    const URL: &str = "https://github.com/o/r/pull/12";

    fn open(red: bool, conflicts: bool, green: bool) -> Option<PrSeen> {
        Some(PrSeen::Open {
            url: URL.into(),
            red,
            conflicts,
            green,
        })
    }

    fn wrap() -> Wrap {
        Wrap {
            done: "phase 1".into(),
            at_ms: 1,
            ..Wrap::default()
        }
    }

    fn line(v: &Verdict) -> &str {
        v.work.as_ref().map_or("", |w| w.line.as_str())
    }

    /// Item `id` (number `300 + id`) on daemon 1, with session 5 on it when `mine`.
    fn piece(id: u32, status: ItemStatus, parent: Option<u32>, mine: bool) -> Item {
        let mut i = item(status);
        (i.id, i.number, i.parent, i.boot) = (id, 300 + id, parent, 1);
        if mine {
            i.sessions = vec![5];
        }
        i
    }

    fn clean() -> Facts {
        Facts {
            work: Some("clean".into()),
            ..Facts::default()
        }
    }

    fn closing(facts: &Facts, items: &[Item], work: Option<Work>) -> Option<Work> {
        let chain = valkyrie_proto::session_work(items, 1, 5);
        close_out(facts, &chain, items, 1, work)
    }

    #[test]
    fn a_shipped_chain_with_clean_work_is_all_clear() {
        use ItemStatus::*;
        let items = vec![
            piece(1, Open, None, false),
            piece(2, Shipped, Some(1), true),
            piece(3, Dropped, Some(1), false),
        ];
        let work = Work {
            stage: Some(Stage::Shipped),
            line: "all clear · phase 1 done".into(),
            ..Work::default()
        };
        let w = closing(&clean(), &items, Some(work)).unwrap();
        assert_eq!(w.close, Some(CloseOut::Clear));
        assert_eq!(w.line, "all clear · close? · phase 1 done");
        // Without a classified line it reads the same.
        let w = closing(&clean(), &items, None).unwrap();
        assert_eq!(
            (w.close, w.line.as_str()),
            (Some(CloseOut::Clear), "all clear · close?")
        );
        // Its own item merged, not shipped yet: done all the same.
        let mut merged = piece(2, Open, None, true);
        merged.pr_merged = true;
        let w = closing(&clean(), &[merged], None).unwrap();
        assert_eq!(w.close, Some(CloseOut::Clear));
    }

    #[test]
    fn what_it_filed_along_the_way_doesnt_hold_it_open() {
        use ItemStatus::*;
        let mut filed = piece(9, Open, None, false);
        filed.filed_by = Some((1, 5));
        let items = vec![piece(2, Shipped, None, true), filed];
        assert_eq!(
            closing(&clean(), &items, None).unwrap().close,
            Some(CloseOut::Clear)
        );
    }

    #[test]
    fn open_pieces_are_named_with_the_next_ready_one() {
        use ItemStatus::*;
        let mut waits = piece(4, Open, Some(1), false);
        waits.blocked_by = vec![3];
        let items = vec![
            piece(1, Open, None, false),
            piece(2, Shipped, Some(1), true),
            piece(3, Open, Some(1), false),
            waits,
        ];
        let work = Work {
            line: "1 left · phase 1 done".into(),
            ..Work::default()
        };
        let w = closing(&clean(), &items, Some(work)).unwrap();
        assert_eq!(w.line, "2 left: #303 #304 · phase 1 done");
        assert_eq!(
            w.close,
            Some(CloseOut::Left {
                left: vec![303, 304],
                next: Some(303),
                back: None,
            })
        );
        // A piece another session is on isn't free to continue with.
        let mut items = items;
        items[2].sessions = vec![8];
        let w = closing(&clean(), &items, None).unwrap();
        assert!(matches!(w.close, Some(CloseOut::Left { next: None, .. })));
    }

    #[test]
    fn its_own_open_item_is_left_and_can_go_back() {
        use ItemStatus::*;
        let items = vec![piece(2, Open, None, true)];
        let w = closing(&clean(), &items, None).unwrap();
        assert_eq!(w.line, "1 left: #302");
        assert_eq!(
            w.close,
            Some(CloseOut::Left {
                left: vec![302],
                next: None,
                back: Some(2),
            })
        );
        // With a PR it can't be returned.
        let mut with_pr = piece(2, Open, None, true);
        with_pr.pr = Some(URL.into());
        let w = closing(&clean(), &[with_pr], None).unwrap();
        assert!(matches!(w.close, Some(CloseOut::Left { back: None, .. })));
    }

    #[test]
    fn nothing_is_offered_while_something_is_in_the_way() {
        use ItemStatus::*;
        let shipped = vec![piece(2, Shipped, None, true)];
        // Shipped, but work left uncommitted: the line says so.
        let dirty = Facts {
            work: Some("uncommitted".into()),
            ..Facts::default()
        };
        let w = closing(&dirty, &shipped, None).unwrap();
        assert_eq!(w.close, None);
        assert_eq!(w.line, "#302 shipped · in the way: uncommitted changes");
        // Not said twice when the marks already say it.
        let marked = Work {
            line: "all clear · x · ⚠ uncommitted changes".into(),
            ..Work::default()
        };
        let w = closing(&dirty, &shipped, Some(marked.clone())).unwrap();
        assert_eq!(w.line, marked.line);
        // An open PR.
        let pr = Facts {
            pr: open(false, false, true),
            ..clean()
        };
        let w = closing(&pr, &shipped, None).unwrap();
        assert_eq!(w.line, "#302 shipped · in the way: PR #12 open");
        // Something on the user.
        let you = Work {
            you: vec!["merge PR #12".into()],
            line: "you: merge PR #12".into(),
            ..Work::default()
        };
        assert_eq!(closing(&clean(), &shipped, Some(you.clone())), Some(you));
        // Never read: nothing to go on.
        assert_eq!(closing(&Facts::default(), &shipped, None), None);
        // Unshipped work that isn't clean: the classifier's line stands.
        let open_item = vec![piece(2, Open, None, true)];
        assert_eq!(closing(&dirty, &open_item, None), None);
    }

    #[test]
    fn an_ad_hoc_session_gets_no_close_out() {
        let mut filed = piece(9, ItemStatus::Shipped, None, false);
        filed.filed_by = Some((1, 5));
        assert_eq!(closing(&clean(), &[filed], None), None);
    }

    #[test]
    fn long_chains_name_three() {
        use ItemStatus::*;
        let mut items = vec![
            piece(1, Open, None, false),
            piece(2, Shipped, Some(1), true),
        ];
        items.extend((3..8).map(|n| piece(n, Open, Some(1), false)));
        let w = closing(&clean(), &items, None).unwrap();
        assert_eq!(w.line, "5 left: #303 #304 #305 +2");
    }

    #[test]
    fn says_merge_ready_with_ci_red_is_marked() {
        let facts = Facts {
            pr: open(true, false, false),
            ..Facts::default()
        };
        let w = Wrap {
            you: vec!["merge PR #12".into()],
            ..wrap()
        };
        let v = classify(&facts, None, &[], Some(&w));
        assert_eq!(v.marks, vec![Mark::ReadyButRed]);
        assert_eq!(
            line(&v),
            "you: merge PR #12 · phase 1 · ⚠ says merge-ready, CI red"
        );
        // The fact sets the stage; the agent's words stay.
        assert_eq!(v.work.as_ref().unwrap().stage, Some(Stage::InPr));
        assert_eq!(v.work.unwrap().you, vec!["merge PR #12"]);
    }

    #[test]
    fn says_your_review_with_no_pr_is_marked() {
        let w = Wrap {
            stage: Some(Stage::YourReview),
            ..wrap()
        };
        for facts in [
            Facts {
                pr: Some(PrSeen::None),
                ..Facts::default()
            },
            Facts {
                work: Some("no-pr".into()),
                ..Facts::default()
            },
        ] {
            let v = classify(&facts, None, &[], Some(&w));
            assert_eq!(v.marks, vec![Mark::NoPr], "{facts:?}");
            assert!(line(&v).ends_with("⚠ no PR found"));
        }
        // Not known (gh couldn't say): no mark.
        let v = classify(&Facts::default(), None, &[], Some(&w));
        assert!(v.marks.is_empty());
    }

    #[test]
    fn done_with_work_left_in_the_tree_is_marked() {
        let facts = |work: &str| Facts {
            work: Some(work.into()),
            ..Facts::default()
        };
        let v = classify(&facts("uncommitted"), None, &[], Some(&wrap()));
        assert_eq!(v.marks, vec![Mark::Uncommitted]);
        assert_eq!(line(&v), "all clear · phase 1 · ⚠ uncommitted changes");
        let v = classify(&facts("unpushed"), None, &[], Some(&wrap()));
        assert_eq!(v.marks, vec![Mark::Unpushed]);
        // Says there's more to do: not a claim of done.
        let w = Wrap {
            left: vec!["#356".into()],
            ..wrap()
        };
        assert!(
            classify(&facts("uncommitted"), None, &[], Some(&w))
                .marks
                .is_empty()
        );
        let w = Wrap {
            stage: Some(Stage::Building),
            ..wrap()
        };
        assert!(
            classify(&facts("uncommitted"), None, &[], Some(&w))
                .marks
                .is_empty()
        );
    }

    #[test]
    fn a_merge_since_the_wrap_up_moves_the_stage_without_a_mark() {
        let facts = Facts {
            pr: Some(PrSeen::Merged { url: URL.into() }),
            ..Facts::default()
        };
        let w = Wrap {
            stage: Some(Stage::YourReview),
            you: vec!["merge PR #12".into()],
            ..wrap()
        };
        let v = classify(&facts, None, &[], Some(&w));
        assert!(v.marks.is_empty());
        let work = v.work.unwrap();
        assert_eq!(work.stage, Some(Stage::Merged));
        assert!(work.you.is_empty());
        assert_eq!(
            work.line,
            "PR #12 merged · was: you: merge PR #12 · phase 1"
        );
        // An item that recorded the merge says the same with no PR read.
        let mut it = item(ItemStatus::Open);
        it.pr = Some(URL.into());
        it.pr_merged = true;
        let v = classify(&Facts::default(), Some(&it), &[], Some(&w));
        assert_eq!(v.work.unwrap().stage, Some(Stage::Merged));
        // Shipped beats merged.
        let v = classify(&facts, Some(&item(ItemStatus::Shipped)), &[], None);
        assert_eq!(line(&v), "#355 shipped");
    }

    #[test]
    fn a_wrap_up_the_facts_agree_with_shows_as_is() {
        let facts = Facts {
            pr: open(false, false, true),
            work: Some("clean".into()),
            ..Facts::default()
        };
        let w = Wrap {
            stage: Some(Stage::YourReview),
            you: vec!["merge PR #12".into()],
            ..wrap()
        };
        let v = classify(&facts, Some(&item(ItemStatus::Open)), &[], Some(&w));
        assert!(v.marks.is_empty());
        assert_eq!(line(&v), "you: merge PR #12 · phase 1");
    }

    #[test]
    fn with_no_wrap_up_the_facts_fill_in() {
        let it = item(ItemStatus::Open);
        let cases = [
            (open(true, false, false), None, "CI red on PR #12"),
            (
                open(false, true, false),
                None,
                "PR #12 conflicts with its base",
            ),
            (open(false, false, true), None, "you: merge PR #12"),
            (open(false, false, false), None, "waiting on CI · PR #12"),
            (
                Some(PrSeen::Closed { url: URL.into() }),
                None,
                "parked: PR #12 closed unmerged",
            ),
            (None, Some("unpushed"), "stalled: commits not pushed"),
        ];
        for (pr, work, want) in cases {
            let facts = Facts {
                pr,
                work: work.map(Into::into),
                ..Facts::default()
            };
            assert_eq!(line(&classify(&facts, Some(&it), &[], None)), want);
        }
        // Nothing to go on: nothing to say, the row keeps its summary.
        assert_eq!(classify(&Facts::default(), Some(&it), &[], None).work, None);
    }

    #[test]
    fn a_trailing_question_is_asked_you() {
        let facts = Facts {
            question: question_line("Done.\n\nShould I use pnpm or npm?"),
            ..Facts::default()
        };
        // An ad-hoc session with nothing to stage: only that.
        let v = classify(&facts, None, &[], None);
        let work = v.work.unwrap();
        assert_eq!(work.line, "asked you: Should I use pnpm or npm?");
        assert_eq!(work.side, Some(WorkSide::AskedYou));
        assert_eq!(work.stage, None);
        // On a PR, both.
        let facts = Facts {
            pr: open(false, false, true),
            ..facts
        };
        assert_eq!(
            line(&classify(&facts, None, &[], None)),
            "asked you: Should I use pnpm or npm? · you: merge PR #12"
        );
        assert_eq!(trailing_question("All tests pass."), None);
        assert_eq!(
            trailing_question("Fixed.\n**Want me to open the PR**").as_deref(),
            Some("Want me to open the PR")
        );
    }

    #[test]
    fn an_ad_hoc_session_with_nothing_to_go_on_has_no_stage() {
        let facts = Facts {
            work: Some("clean".into()),
            ..Facts::default()
        };
        assert_eq!(classify(&facts, None, &[], None).work, None);
        // Its wrap-up shows as written.
        let v = classify(&facts, None, &[], Some(&wrap()));
        assert_eq!(line(&v), "all clear · phase 1");
        assert_eq!(v.work.unwrap().stage, None);
    }

    /// Plan doc 21 its session wrote, about item `item`.
    fn plan_on(item: Option<u32>, approved: bool) -> Plan {
        Plan {
            id: 21,
            at_ms: 1,
            approved,
            item,
        }
    }

    #[test]
    fn an_approved_plan_accepts_pieces_of_its_own_item() {
        let parent = piece(1, ItemStatus::Open, None, true);
        let items = vec![parent.clone(), piece(2, ItemStatus::Open, None, false)];
        let approved = [plan_on(Some(1), true)];
        assert_eq!(accepted_via(&approved, 1, None, &items), Some(21));
        // Not approved yet, or a side find under another item: a proposal.
        assert_eq!(
            accepted_via(&[plan_on(Some(1), false)], 1, None, &items),
            None
        );
        assert_eq!(accepted_via(&approved, 2, None, &items), None);
        // A session with no plans (another session's plan) accepts nothing.
        assert_eq!(accepted_via(&[], 1, Some(1), &items), None);
    }

    #[test]
    fn a_plan_written_before_its_item_stands_for_the_item_the_session_is_on() {
        let items = vec![piece(1, ItemStatus::Open, None, true)];
        let approved = [plan_on(None, true)];
        assert_eq!(accepted_via(&approved, 1, Some(1), &items), Some(21));
        assert_eq!(accepted_via(&approved, 1, None, &items), None);
        // The doc's own item wins over the one the session moved on to.
        assert_eq!(
            accepted_via(&[plan_on(Some(9), true)], 1, Some(1), &items),
            None
        );
    }

    #[test]
    fn a_plan_never_accepts_pieces_of_an_item_the_user_has_not() {
        let items = vec![piece(1, ItemStatus::Proposed, None, true)];
        assert_eq!(
            accepted_via(&[plan_on(Some(1), true)], 1, Some(1), &items),
            None
        );
        let shipped = vec![piece(1, ItemStatus::Shipped, None, true)];
        assert_eq!(
            accepted_via(&[plan_on(Some(1), true)], 1, Some(1), &shipped),
            None
        );
    }

    #[test]
    fn past_the_cap_pieces_come_in_as_proposals() {
        let mut items = vec![piece(1, ItemStatus::Open, None, true)];
        for n in 0..PLAN_PIECES as u32 {
            let mut p = piece(10 + n, ItemStatus::Open, Some(1), false);
            p.via_plan = Some(21);
            items.push(p);
        }
        // Dropped ones count: dropping one doesn't make room for another.
        items[1].status = ItemStatus::Dropped;
        assert_eq!(
            accepted_via(&[plan_on(Some(1), true)], 1, None, &items),
            None
        );
        items.pop();
        assert_eq!(
            accepted_via(&[plan_on(Some(1), true)], 1, None, &items),
            Some(21)
        );
    }

    #[test]
    fn a_plan_waits_on_approval_until_a_comment_or_a_prompt() {
        let it = item(ItemStatus::Open);
        let facts = Facts {
            prompt_ms: 100,
            ..Facts::default()
        };
        let plan = |at_ms, approved| Plan {
            item: None,
            id: 18,
            at_ms,
            approved,
        };
        let v = classify(&facts, Some(&it), &[plan(200, false)], None);
        let work = v.work.unwrap();
        assert_eq!(work.stage, Some(Stage::Planning));
        assert_eq!(work.line, "you: approve plan (doc 18)");
        assert_eq!(
            classify(&facts, Some(&it), &[plan(200, true)], None).work,
            None
        );
        // Written before the user's last prompt: answered in the chat.
        assert_eq!(
            classify(&facts, Some(&it), &[plan(50, false)], None).work,
            None
        );
    }

    /// Backlog #796: a wrap-up that forgets the plan doesn't hide its approval.
    #[test]
    fn a_wrap_up_that_leaves_out_the_plan_still_asks_for_its_approval() {
        let facts = Facts {
            prompt_ms: 100,
            ..clean()
        };
        let plan = |at_ms, approved| {
            [Plan {
                item: None,
                id: 18,
                at_ms,
                approved,
            }]
        };
        let work = |plans: &[Plan], you: &[&str]| {
            let wrap = Wrap {
                you: you.iter().map(|y| (*y).to_owned()).collect(),
                ..wrap()
            };
            classify(&facts, None, plans, Some(&wrap)).work.unwrap()
        };
        let asks = "approve plan (doc 18)";
        let forgot = work(&plan(200, false), &[]);
        assert_eq!(forgot.you, [asks]);
        assert_eq!(forgot.line, "you: approve plan (doc 18) · phase 1");
        assert_eq!(forgot.stage, Some(Stage::Planning));
        // Beside what it did ask, another doc's approval included.
        for other in [
            "pick a name",
            "approve plan (doc 180)",
            "approve the mockup",
        ] {
            assert_eq!(work(&plan(200, false), &[other]).you, [other, asks]);
        }
        // Asked already, in its own words: once.
        for said in [asks, "read doc #18", "Approve the plan", "review the plan"] {
            assert_eq!(work(&plan(200, false), &[said]).you, [said]);
        }
        // Approved, or answered in the chat since: nothing to ask.
        for plans in [plan(200, true), plan(50, false)] {
            assert_eq!(work(&plans, &[]).line, "all clear · phase 1");
        }
    }

    #[test]
    fn approving_comments() {
        for c in [
            "lgtm",
            "LGTM!",
            "go",
            "Go ahead",
            "looks good to me",
            "👍",
            "yes please",
            "ok do it",
        ] {
            assert!(approves(c), "{c}");
        }
        for c in [
            "going to think about it",
            "don't go yet",
            "why this order?",
            "not yet",
            "golang?",
            "hold on, what about codex",
            "sounds good, but keep it small",
        ] {
            assert!(!approves(c), "{c}");
        }
    }

    /// Backlog #407: an approving start with a change or a question after it is
    /// feedback, not an approval, now that an approval lets the plan's pieces
    /// come in accepted (#364).
    #[test]
    fn approval_with_a_change_or_question_holds() {
        for c in [
            "great, but split step 3",
            "ok, one change first",
            "sure, except step 2",
            "looks good, though rename the flag",
            "lgtm, just rename step 2",
            "yes, and add a test for the cap",
            "ok?",
            "sounds good, why the cap of 8?",
            "makes sense. can we drop step 4",
            "go ahead after #415 merges",
        ] {
            assert!(!approves(c), "{c}");
        }
        for c in [
            "great, thanks!",
            "Yes, ship it",
            "sure, makes sense",
            "ok 👍",
            "lgtm, go ahead",
            "Looks good to me, go for it.",
            "let’s do it",
        ] {
            assert!(approves(c), "{c}");
        }
    }

    #[test]
    fn marks_read_back_from_their_keys() {
        for m in Mark::ALL {
            assert_eq!(Mark::parse_str(m.key()), Some(m));
        }
    }

    #[test]
    fn a_turn_that_did_work_is_nudged_once_unless_it_wrapped_asked_or_waits() {
        let t = |wrapped, worked, asking| Turn {
            wrapped,
            worked,
            asking,
        };
        assert!(nudge(t(false, true, false), false, Some("Pushed the fix.")));
        // Never twice in a row.
        assert!(!nudge(t(false, true, false), true, Some("Pushed the fix.")));
        assert!(!nudge(t(true, true, false), false, None));
        // Answering a question isn't work to report.
        assert!(!nudge(
            t(false, false, false),
            false,
            Some("It's in lib.rs.")
        ));
        assert!(!nudge(t(false, true, true), false, None));
        assert!(!nudge(
            t(false, true, false),
            false,
            Some("Fixed it. Should I also update the docs?")
        ));
    }

    #[test]
    fn commits_pushes_and_pr_changes_ship_but_reads_and_builds_dont() {
        for c in [
            "git add -A && git commit -m x",
            "cd /r && git push -u origin feat/x",
            "gh pr create --title t",
            "(cd r; gh pr comment 3 -b hi)",
        ] {
            assert!(ships(c), "{c}");
        }
        for c in [
            "git status",
            "git log --oneline",
            "cargo test",
            "gh pr view 3",
        ] {
            assert!(!ships(c), "{c}");
        }
    }

    /// Backlog #571: a merge isn't asked for while its review is under way, the
    /// wrap-up's words included; settled, the ask says how the review went.
    #[test]
    fn a_review_under_way_holds_the_merge_back() {
        let review = |holds, note: &str| PieceReview {
            holds,
            note: note.into(),
            since_ms: 1,
        };
        let mut facts = Facts {
            pr: Some(PrSeen::Open {
                url: "https://github.com/o/r/pull/12".into(),
                red: false,
                conflicts: false,
                green: true,
            }),
            reviews: vec![(12, review(true, "review of PR #12"))],
            ..Default::default()
        };
        let wrap = Wrap {
            stage: Some(Stage::YourReview),
            you: vec!["merge PR #12".into(), "ship #3".into()],
            ..Default::default()
        };
        let work = |f: &Facts, w: Option<&Wrap>| classify(f, None, &[], w).work.unwrap();
        let bare = work(&facts, None);
        assert_eq!((bare.stage, bare.you), (Some(Stage::InPr), vec![]));
        assert_eq!(bare.line, "waiting on review of PR #12");
        let said = work(&facts, Some(&wrap));
        assert_eq!(said.you, ["ship #3"]);
        assert!(said.line.starts_with("waiting on review of PR #12 · "));

        facts.reviews[0].1 = review(false, "not reviewed in time");
        let asks = "merge PR #12 (not reviewed in time)";
        assert_eq!(work(&facts, None).you, [asks]);
        assert_eq!(work(&facts, Some(&wrap)).you, [asks, "ship #3"]);
    }

    /// Backlog #592: nor while its checks run, whichever pull request it names.
    #[test]
    fn running_checks_hold_the_merge_back() {
        let mut facts = Facts {
            pr: Some(PrSeen::Open {
                url: "https://github.com/o/r/pull/12".into(),
                red: false,
                conflicts: false,
                green: false,
            }),
            unchecked: vec![12, 13],
            ..Default::default()
        };
        let work = |f: &Facts, you: &[&str]| {
            let wrap = Wrap {
                stage: Some(Stage::YourReview),
                you: you.iter().map(|y| (*y).to_owned()).collect(),
                ..Default::default()
            };
            classify(f, None, &[], Some(&wrap)).work.unwrap()
        };
        let own = work(&facts, &["merge it", "ship #3"]);
        assert_eq!(own.you, ["ship #3"]);
        assert!(
            own.line
                .starts_with("waiting on CI · PR #12 · you: ship #3")
        );
        let other = work(&facts, &["merge PR #13"]);
        assert!(other.you.is_empty());
        assert!(other.line.starts_with("waiting on CI · PR #13 · "));
        assert_eq!(work(&facts, &["merge PR #14"]).you, ["merge PR #14"]);
        facts.unchecked.clear();
        assert_eq!(work(&facts, &["merge PR #12"]).you, ["merge PR #12"]);
    }
}
