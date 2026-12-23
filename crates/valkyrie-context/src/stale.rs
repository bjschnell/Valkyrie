//! Decisions that may have gone out of date (DESIGN §6.4): ones about things that
//! change get a review date, and ones about files are anchored to them, so a file
//! deleted or rewritten since the decision was confirmed flags it for review.

use std::path::Path;
use valkyrie_proto::{Decision, DecisionKind, DecisionStatus};

/// Review interval, in days, for decisions about versions and endpoints.
pub const VOLATILE_DAYS: u32 = 30;
/// Review interval, in days, for any other decision that isn't held everywhere
/// (backlog #534): past it, the block marks it and health lists it until the
/// user confirms it again.
pub const REVIEW_DAYS: u32 = 60;
/// Lines changed in a decision's files since it was confirmed that call for a
/// second look.
pub const CHURN_LINES: u64 = 150;

/// Files a decision's text names that exist in the project, relative to `root`:
/// tokens with a slash or an extension, found below `root` (or `cwd`).
pub fn anchors(root: &Path, cwd: &Path, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Ok(root) = valkyrie_proto::canonical(root) else {
        return out;
    };
    for token in text.split(|c: char| c.is_whitespace() || "`'\"(),;:<>[]{}".contains(c)) {
        let token = token.trim_end_matches(['.', '!', '?']);
        let looks_like_path = token.contains('/')
            || token.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty()
                    && (1..=5).contains(&ext.len())
                    && ext.chars().all(|c| c.is_ascii_alphanumeric())
            });
        if !looks_like_path || token.contains("://") || token.len() > 200 {
            continue;
        }
        let path = Path::new(token);
        let found = [root.join(path), cwd.join(path)]
            .into_iter()
            .chain(path.is_absolute().then(|| path.to_path_buf()))
            .find(|p| p.exists());
        let Some(found) = found else { continue };
        let Ok(found) = valkyrie_proto::canonical(&found) else {
            continue;
        };
        let Ok(rel) = found.strip_prefix(&root) else {
            continue;
        };
        let rel = rel.display().to_string();
        // Decision files can be exported to a repo shared across platforms, and
        // Git pathspecs use forward slashes on Windows too.
        #[cfg(windows)]
        let rel = rel.replace('\\', "/");
        if !rel.is_empty() && !out.contains(&rel) {
            out.push(rel);
        }
    }
    out.truncate(8);
    out
}

/// Whether a decision is about something that changes on its own schedule:
/// versions (`1.2`, `v3`) or URLs.
pub fn volatile(text: &str) -> bool {
    text.contains("://")
        || text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
            .any(|w| {
                let w = w.strip_prefix('v').unwrap_or(w);
                let parts: Vec<&str> = w.split('.').collect();
                parts.len() >= 2
                    && parts.len() <= 4
                    && parts
                        .iter()
                        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
            })
}

/// When a decision was last confirmed: when a human said it holds, else when it was
/// last changed.
pub fn confirmed(d: &Decision) -> u64 {
    if d.fresh.confirmed > 0 {
        d.fresh.confirmed
    } else {
        d.updated
    }
}

/// The day the user last stood behind `d`, `YYYY-MM-DD`: when they accepted or
/// reconfirmed it. What agents are shown beside it, so an old note reads as old.
pub fn accepted_on(d: &Decision) -> Option<String> {
    let at = confirmed(d);
    (at > 0).then(|| crate::docs::rfc3339(at).get(..10).unwrap_or("?").to_owned())
}

/// `#id [kind, date] title`: how agents see a decision named, dated by
/// [`accepted_on`] when it has a date.
pub fn head(d: &Decision) -> String {
    match accepted_on(d) {
        Some(day) => format!("#{} [{}, {day}] {}", d.id, d.kind.as_str(), d.title),
        None => format!("#{} [{}] {}", d.id, d.kind.as_str(), d.title),
    }
}

/// When `d` is due for another look: [`confirmed`] plus its own `review_every`
/// when it has one (versions, URLs, or set by the user), else plus
/// [`REVIEW_DAYS`]. `None` for what holds everywhere without dating (pinned
/// decisions and constraints), and for skills and policies, which have their
/// own checks (unread skills, overrides), and for one with no date at all.
pub fn review_on(d: &Decision) -> Option<u64> {
    let since = confirmed(d);
    if since == 0 {
        return None;
    }
    let days = match d.fresh.review_every {
        Some(days) => days,
        None if d.pinned => return None,
        None => match d.kind {
            DecisionKind::Constraint | DecisionKind::Skill | DecisionKind::Policy => {
                return None;
            }
            _ => REVIEW_DAYS,
        },
    };
    Some(since + u64::from(days) * 86_400)
}

/// Whether active `d` is past its [`review_on`] date at `now`: what the block
/// marks "may be out of date" and health lists, until the user confirms it.
pub fn past_review(d: &Decision, now: u64) -> bool {
    d.status == DecisionStatus::Active && review_on(d).is_some_and(|at| now >= at)
}

/// The ones of `list` [`past_review`] at `now` that the daemon hasn't flagged
/// already (`fresh.review`), oldest first: health's "past its review date".
pub fn past_due(list: &[Decision], now: u64) -> Vec<&Decision> {
    let mut out: Vec<&Decision> = list
        .iter()
        .filter(|d| d.fresh.review.is_none() && past_review(d, now))
        .collect();
    out.sort_by_key(|d| (confirmed(d), d.id));
    out
}

/// Health's line for a decision [`past_review`]: when it was accepted, its
/// title, and how to confirm it.
pub fn past_review_line(d: &Decision, valk: &str) -> String {
    format!(
        "#{} past its review date (accepted {}): {} (`{valk} decisions confirm {}` if it still holds)",
        d.id,
        accepted_on(d).unwrap_or_else(|| "?".to_owned()),
        d.title,
        d.id
    )
}

/// Why an active decision is due for review by date, if it is: only the ones
/// with their own `review_every`, which go on the review queue. The rest past
/// [`review_on`] are only marked and listed (there are many at once).
pub fn due(d: &Decision, now: u64) -> Option<String> {
    let days = d.fresh.review_every?;
    let at = confirmed(d) + u64::from(days) * 86_400;
    (d.status == DecisionStatus::Active && now >= at).then(|| {
        format!(
            "due for review: it's about something that changes, last confirmed over {days} days ago"
        )
    })
}

/// Whether `commit` names a commit, as `git rev-parse` prints one, and nothing else:
/// it reaches `git diff`'s arguments, and files and clients can set it.
pub fn valid_commit(commit: &str) -> bool {
    (4..=64).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

/// How the files a text names have changed since `commit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// One of them no longer exists.
    Gone(String),
    /// Lines added and removed in them, [`CHURN_LINES`] or more in all.
    Churn { added: u64, removed: u64 },
}

/// Whether `anchors` (files under `root`) changed enough since `commit` to doubt
/// what was said about them: one deleted, or [`CHURN_LINES`] lines changed on
/// `root`'s side since it and `commit` forked. Runs `git` in `root`. Shared by
/// decisions and the retro's lessons (ADR-0017 §6, ADR-0025 §5).
pub fn changed(root: &Path, anchors: &[String], commit: Option<&str>) -> Option<Change> {
    if anchors.is_empty() {
        return None;
    }
    if let Some(gone) = anchors.iter().find(|a| !root.join(a).exists()) {
        return Some(Change::Gone(gone.clone()));
    }
    let commit = commit.filter(|c| valid_commit(c))?;
    // From where `commit` and `root`'s `HEAD` forked (`A...B`), not from `commit`
    // itself: a text written in a worktree records that worktree's `HEAD`, and
    // its branch's own unmerged edits aren't changes since (#169). On `root`'s
    // own history the fork point is `commit`, so nothing else changes.
    let range = format!("{commit}...HEAD");
    let mut args = vec!["diff", "--numstat", "--end-of-options", &range, "--"];
    args.extend(anchors.iter().map(String::as_str));
    let stdout = crate::git::Git::at(root, std::time::Duration::from_secs(30))
        .run(&args)
        .ok()?;
    let (mut added, mut removed) = (0u64, 0u64);
    for line in String::from_utf8_lossy(&stdout).lines() {
        let mut cols = line.split('\t');
        added += cols.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        removed += cols.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    }
    (added + removed >= CHURN_LINES).then_some(Change::Churn { added, removed })
}

/// Why an active decision's files suggest it may no longer hold: one deleted, or
/// many lines changed since the commit it was confirmed at. Runs `git` in `root`.
pub fn churn(root: &Path, d: &Decision) -> Option<String> {
    if d.status != DecisionStatus::Active {
        return None;
    }
    match changed(root, &d.fresh.anchors, d.provenance.commit.as_deref())? {
        Change::Gone(gone) => Some(format!("{gone} no longer exists")),
        Change::Churn { added, removed } => Some(format!(
            "{} changed a lot since it was confirmed (+{added}/-{removed})",
            d.fresh.anchors.join(", ")
        )),
    }
}

/// Why `d` should be looked at again, if it should.
pub fn review(root: &Path, d: &Decision, now: u64) -> Option<String> {
    due(d, now).or_else(|| churn(root, d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{DecisionKind, Freshness, Provenance};

    fn decision(fresh: Freshness, commit: Option<&str>) -> Decision {
        Decision {
            id: 1,
            project: "/r".into(),
            title: "t".into(),
            body: String::new(),
            kind: DecisionKind::Decision,
            status: DecisionStatus::Active,
            created: 0,
            updated: 1000,
            supersedes: None,
            superseded_by: None,
            pinned: false,
            scope: Vec::new(),
            proposed_scope: None,
            scope_asked: false,
            provenance: Provenance {
                commit: commit.map(str::to_owned),
                ..Provenance::default()
            },
            fresh,
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn anchors_are_the_files_a_decision_names() {
        let root = std::env::temp_dir().join(format!("valk-anchors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/sub")).unwrap();
        std::fs::write(root.join("src/sub/auth.rs"), "").unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let text = "Keep `src/sub/auth.rs` small (see Cargo.toml). Not src/missing.rs, \
                    nor https://x.y/z, nor e.g. or v1.2.";
        assert_eq!(
            anchors(&root, &root.join("src"), text),
            ["src/sub/auth.rs", "Cargo.toml"]
        );
        assert_eq!(
            anchors(&root, &root.join("src"), "sub/auth.rs is it"),
            ["src/sub/auth.rs"]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_hex_commits_reach_git() {
        assert!(valid_commit("abc1234") && valid_commit(&"f".repeat(40)));
        for bad in ["--output=/tmp/x", "HEAD", "abc", "abc1234 x", "", "ab-cd"] {
            assert!(!valid_commit(bad), "{bad}");
        }
        let d = decision(
            Freshness {
                anchors: vec!["Cargo.toml".into()],
                ..Freshness::default()
            },
            Some("--output=/tmp/valk-pwned"),
        );
        assert!(churn(Path::new(env!("CARGO_MANIFEST_DIR")), &d).is_none());
        assert!(!Path::new("/tmp/valk-pwned").exists());
    }

    #[test]
    fn versions_and_urls_are_volatile() {
        assert!(volatile("Pin tokio to 1.47"));
        assert!(volatile("Use the v2 API at https://api.x.com"));
        assert!(volatile("node v20.11.0 only"));
        assert!(!volatile("Use pnpm, not npm"));
        assert!(!volatile("Keep src/auth.rs small. Really."));
    }

    #[test]
    fn due_after_its_interval_from_the_last_confirmation() {
        let mut d = decision(
            Freshness {
                review_every: Some(30),
                ..Freshness::default()
            },
            None,
        );
        assert!(due(&d, 1000 + 29 * 86_400).is_none());
        assert!(due(&d, 1000 + 30 * 86_400).is_some());
        d.fresh.confirmed = 40 * 86_400;
        assert!(due(&d, 41 * 86_400).is_none());
        d.fresh.review_every = None;
        assert!(due(&d, u64::MAX / 2).is_none());
    }

    #[test]
    fn an_undated_decision_is_past_review_sixty_days_after_its_confirmation() {
        let day = 86_400;
        let mut d = decision(Freshness::default(), None);
        assert_eq!(review_on(&d), Some(1000 + 60 * day));
        assert!(!past_review(&d, 1000 + 59 * day));
        assert!(past_review(&d, 1000 + 60 * day));
        // Not on the review queue: only marked and listed.
        assert!(due(&d, 1000 + 60 * day).is_none());
        // Confirming it starts the count again.
        d.fresh.confirmed = 100 * day;
        assert!(!past_review(&d, 159 * day));
        assert!(past_review(&d, 160 * day));
        // A version or URL keeps its 30 days.
        d.fresh.review_every = Some(VOLATILE_DAYS);
        assert_eq!(review_on(&d), Some(130 * day));
        d.status = DecisionStatus::Retired;
        assert!(!past_review(&d, u64::MAX / 2));
    }

    #[test]
    fn pinned_constraints_skills_and_policies_have_no_default_review_date() {
        let mut d = decision(Freshness::default(), None);
        d.pinned = true;
        assert_eq!(review_on(&d), None);
        // What the user dated still comes due, pinned or not.
        d.fresh.review_every = Some(30);
        assert!(review_on(&d).is_some());
        for kind in [
            DecisionKind::Constraint,
            DecisionKind::Skill,
            DecisionKind::Policy,
        ] {
            let mut d = decision(Freshness::default(), None);
            d.kind = kind;
            assert_eq!(review_on(&d), None, "{kind:?}");
            assert!(!past_review(&d, u64::MAX / 2));
        }
        for kind in [
            DecisionKind::Gotcha,
            DecisionKind::Pattern,
            DecisionKind::Fix,
        ] {
            let mut d = decision(Freshness::default(), None);
            d.kind = kind;
            assert!(review_on(&d).is_some(), "{kind:?}");
        }
    }

    #[test]
    fn health_lists_past_review_ones_oldest_first_and_skips_flagged_ones() {
        let day = 86_400;
        let mut a = decision(Freshness::default(), None);
        a.id = 7;
        a.fresh.confirmed = 10 * day;
        a.title = "Newer".into();
        let mut b = decision(Freshness::default(), None);
        b.id = 3;
        b.fresh.confirmed = 5 * day;
        let mut flagged = decision(Freshness::default(), None);
        flagged.id = 9;
        flagged.fresh.review = Some("a.rs no longer exists".into());
        let list = [a, b, flagged];
        let past: Vec<u32> = past_due(&list, 100 * day).iter().map(|d| d.id).collect();
        assert_eq!(past, [3, 7]);
        assert_eq!(
            past_review_line(&list[0], "valk"),
            "#7 past its review date (accepted 1970-01-11): Newer (`valk decisions confirm 7` if it still holds)"
        );
    }

    #[test]
    fn churn_in_a_decisions_files_flags_it() {
        let root = std::env::temp_dir().join(format!("valk-churn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        std::fs::write(root.join("a.rs"), "x\n").unwrap();
        std::fs::write(root.join("b.rs"), "x\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "one"]);
        let at = git(&root, &["rev-parse", "--short", "HEAD"]);
        let anchored = |files: &[&str]| {
            decision(
                Freshness {
                    anchors: files.iter().map(|s| s.to_string()).collect(),
                    ..Freshness::default()
                },
                Some(&at),
            )
        };
        assert!(churn(&root, &anchored(&["a.rs"])).is_none());
        std::fs::write(root.join("a.rs"), "y\n".repeat(200)).unwrap();
        std::fs::remove_file(root.join("b.rs")).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "two"]);
        let why = churn(&root, &anchored(&["a.rs"])).unwrap();
        assert!(
            why.starts_with("a.rs changed a lot since it was confirmed (+200/-1)"),
            "{why}"
        );
        assert_eq!(
            churn(&root, &anchored(&["b.rs"])).unwrap(),
            "b.rs no longer exists"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// #169: a decision written in a worktree records that worktree's `HEAD`, but
    /// staleness runs in the main checkout. Only what changed on the main
    /// checkout's side since the two forked counts, not the branch's own work.
    #[test]
    fn a_worktrees_own_unmerged_work_isnt_churn() {
        let base = std::env::temp_dir().join(format!("valk-churn-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, wt) = (base.join("repo"), base.join("repo-feat"));
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.rs"), "x\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "one"]);
        git(
            &root,
            &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
        );
        // The branch rewrites a.rs, and the decision is written there.
        std::fs::write(wt.join("a.rs"), "branch\n".repeat(200)).unwrap();
        git(&wt, &["commit", "-qam", "branch work"]);
        let at = git(&wt, &["rev-parse", "--short", "HEAD"]);
        let d = decision(
            Freshness {
                anchors: vec!["a.rs".into()],
                ..Freshness::default()
            },
            Some(&at),
        );
        assert_eq!(churn(&root, &d), None, "the branch's own edits");
        // Merged: still the same work, not a change since.
        git(&root, &["merge", "-q", "--no-ff", "-m", "merge", "feat"]);
        assert_eq!(churn(&root, &d), None, "merged as it was");
        // Main then rewrites it: that counts.
        std::fs::write(root.join("a.rs"), "main\n".repeat(200)).unwrap();
        git(&root, &["commit", "-qam", "main work"]);
        let why = churn(&root, &d).unwrap();
        assert!(
            why.starts_with("a.rs changed a lot since it was confirmed (+200/-200)"),
            "{why}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
}
