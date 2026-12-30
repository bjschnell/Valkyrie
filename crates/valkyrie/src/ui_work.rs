//! UI work starting without an approved mockup (backlog #734): what an edit draws is
//! counted on the item before it's made, and the agent is told once, the edit going
//! through either way. Silent on any error and quick to give up: a reminder must
//! never cost an edit. What reads as a new screen is `valkyrie_context::ui_rule`'s to
//! say.

use serde_json::Value;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use valkyrie_context::backlog::Backlog;
use valkyrie_context::git::Git;
use valkyrie_context::mockups::Tell;
use valkyrie_context::ui_rule::{self, Drew};
use valkyrie_proto::Item;

/// Largest file read to see what a change adds to it.
const MAX_READ: u64 = 4 << 20;

fn read(path: &Path) -> Option<String> {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_READ);
    small.then(|| std::fs::read_to_string(path).ok()).flatten()
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// What an editing tool call is about to draw, and the repository and file it's in.
/// The cheap looks come first: most edits stop at the file's name.
fn drawing(payload: &Value, cwd: &Path) -> Option<(std::path::PathBuf, String, Drew)> {
    let input = &payload["tool_input"];
    let file = cwd.join(input["file_path"].as_str().filter(|f| !f.is_empty())?);
    if !ui_rule::looks_at(file.file_name()?.to_str()?) {
        return None;
    }
    let word = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
    let there = file.exists();
    let (old, new) = match payload["tool_name"].as_str()? {
        "Write" => (
            read(&file).unwrap_or_default(),
            input["content"].as_str()?.to_owned(),
        ),
        "Edit" => (word(input, "old_string"), word(input, "new_string")),
        "MultiEdit" => {
            let edits = input["edits"].as_array()?;
            let all = |key: &str| edits.iter().map(|e| word(e, key) + "\n").collect();
            (all("old_string"), all("new_string"))
        }
        _ => return None,
    };
    let ratatui = || read(&file).is_some_and(|t| t.contains("ratatui"));
    // Its name alone, then, now it's worth it, where it is in its repository.
    let name = file.file_name()?.to_str()?;
    if ui_rule::drew(name, &old, &new, there, ratatui).nothing() {
        return None;
    }
    let (root, path) = valkyrie_context::scope::locate(&file, cwd)?;
    let drew = ui_rule::drew(&path, &old, &new, there, ratatui);
    (!drew.nothing()).then_some((root, path, drew))
}

/// Before an edit: what to tell the agent about the screen it's starting, if it is.
/// `item` is the one this session is on, asked for only when the edit draws.
pub fn before_edit(
    payload: &Value,
    cwd: &Path,
    item: impl FnOnce() -> Option<Item>,
    backlog: &Backlog,
) -> Option<String> {
    let (root, path, drew) = drawing(payload, cwd)?;
    let item = item()?;
    if !ours(&item, backlog) || item.project.as_deref() != Some(&root) {
        return None;
    }
    if !backlog.draw(item.id, drew, now()).ok()? {
        return None;
    }
    // A subagent's edit counts, but its parent is who makes a mockup.
    if !payload["agent_id"].is_null() {
        return None;
    }
    let tell = backlog.tell_drawing(item.id, now()).ok()??;
    Some(says(tell, item.number, &path))
}

/// Whether `item` is an open one of this backlog. A daemon that keeps its backlog
/// elsewhere has another by that number, or none.
fn ours(item: &Item, backlog: &Backlog) -> bool {
    let kept = backlog.get(item.id);
    kept.is_ok_and(|k| k.created == item.created && !k.closed())
}

/// How to make one, or say it's small: the hook's words and the stop's.
pub const MAKE_ONE: &str = "make a mockup of it and record it with every picture in one go: `valk todo step mockup --image desktop=<file> --image phone=<file>` (or `--link <url>`). It waits for the user in Needs you, and you're told what they say. If it's a small fix, not a new screen or layout, say so in a line and carry on: `valk todo step mockup --skip \"small fix: <what>\"`.";

fn says(tell: Tell, number: u32, path: &str) -> String {
    match tell {
        Tell::MakeOne => format!(
            "Valkyrie: #{number} looks like a new screen or layout ({path}), and the user approves a mockup before one is built. Take a screenshot of how it is now if there's something to see, then {MAKE_ONE} Meanwhile build what goes under the screen, not the screen itself. You're told this once."
        ),
        Tell::Waits => format!(
            "Valkyrie: the mockup for #{number} still waits on the user, and this edit ({path}) builds a screen. Build what goes under it meanwhile, then end your turn: you're told their answer. You're told this once."
        ),
    }
}

/// At a stop: whether `item`'s branch draws a new screen or layout its edits didn't
/// show, as when a shell wrote the files or the agent's hooks don't reach it. Keeps
/// what it finds. Never on the default branch, where the changes may be anyone's.
pub fn drew_since(item: &Item, cwd: &Path, backlog: &Backlog) -> bool {
    if backlog.draws_ui(item.id) {
        return true;
    }
    let dir = match &item.checkout {
        Some(c) if c.is_dir() => c.as_path(),
        _ => cwd,
    };
    let root = valkyrie_context::project::root(dir);
    if item.project.as_deref() != Some(&root) {
        return false;
    }
    let drew = branch(dir).unwrap_or_default();
    // All of it at once, so not on top of the edits counted one by one.
    drew.enough(0)
        && backlog
            .draw(item.id, Drew { file: true, ..drew }, now())
            .is_ok()
}

fn branch(dir: &Path) -> Option<Drew> {
    let default = valkyrie_daemon::work::default_branch_at(dir)?;
    if valkyrie_daemon::work::current_branch(dir)? == default {
        return None;
    }
    let git = Git::at(dir, Duration::from_secs(3));
    let said = |args: &[&str]| {
        let out = git.run(args).ok()?;
        Some(String::from_utf8_lossy(&out).into_owned())
    };
    let base = [format!("origin/{default}"), default]
        .iter()
        .find_map(|b| said(&["merge-base", "HEAD", b]))?;
    let top = said(&["rev-parse", "--show-toplevel"])?;
    let top = Path::new(top.trim());
    let ratatui = |path: &str| read(&top.join(path)).is_some_and(|t| t.contains("ratatui"));
    let mut drew = ui_rule::diff(
        &said(&[
            "diff",
            "--unified=0",
            "--no-renames",
            "--no-ext-diff",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base.trim(),
        ])?,
        ratatui,
    );
    let new = [
        "ls-files",
        "--others",
        "--exclude-standard",
        "--full-name",
        "-z",
    ];
    for path in said(&new)?.split('\0').filter(|p| ui_rule::looks_at(p)) {
        let text = read(&top.join(path)).unwrap_or_default();
        let one = ui_rule::drew(path, "", &text, false, || false);
        drew.file |= one.file;
        drew.marks = drew.marks.saturating_add(one.marks);
    }
    Some(drew)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use valkyrie_proto::{NewItem, NewStep, StepKind, StepOutcome};

    struct At {
        dir: PathBuf,
        repo: PathBuf,
        backlog: Backlog,
        item: Item,
    }

    impl Drop for At {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn git(repo: &Path, args: &[&str]) {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let mut git = std::process::Command::new("git");
        git.current_dir(repo).args(who).args(args);
        assert!(git.output().unwrap().status.success(), "git {args:?}");
    }

    fn at(name: &str) -> At {
        let dir = std::env::temp_dir().join(format!("valk-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app/src")).unwrap();
        let repo = valkyrie_proto::canonical(&dir.join("app")).unwrap();
        std::fs::write(repo.join("src/App.tsx"), "export const App = () => null;\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "one"]);
        git(&repo, &["checkout", "-qb", "feat/alerts"]);
        let backlog = Backlog::new(dir.join("backlog"));
        let new = NewItem {
            title: "Alerts page".into(),
            cwd: Some(repo.clone()),
            ..Default::default()
        };
        let mut item = backlog.add(&new, "human", 1).unwrap();
        item.project = Some(valkyrie_context::project::root(&repo));
        At {
            dir,
            repo,
            backlog,
            item,
        }
    }

    impl At {
        fn edit(&self, tool: &str, input: Value, more: Value) -> Option<String> {
            let mut p =
                json!({"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input});
            for (k, v) in more.as_object().unwrap() {
                p[k] = v.clone();
            }
            before_edit(&p, &self.repo, || Some(self.item.clone()), &self.backlog)
        }

        fn write(&self, file: &str, content: &str) -> Option<String> {
            let input = json!({"file_path": self.repo.join(file), "content": content});
            self.edit("Write", input, json!({}))
        }
    }

    #[test]
    fn a_new_screen_is_told_of_once_and_the_edit_goes_through() {
        let at = at("new");
        let said = at.write("src/Alerts.tsx", "<main>hi</main>").unwrap();
        for part in [
            "src/Alerts.tsx",
            "step mockup --image",
            "--skip",
            "told this once",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert_eq!(at.write("src/More.tsx", "<main>hi</main>"), None);
    }

    #[test]
    fn small_edits_add_up_to_a_layout() {
        let at = at("adds");
        let edit = |new: &str| {
            let input = json!({"file_path": at.repo.join("src/App.tsx"), "old_string": "null", "new_string": new});
            at.edit("Edit", input, json!({}))
        };
        assert_eq!(edit(&"<li>a</li>".repeat(20)), None);
        assert_eq!(edit("<b>a</b>"), None);
        assert!(edit(&"<li>a</li>".repeat(5)).is_some());
    }

    #[test]
    fn a_small_fix_and_work_with_no_ui_hear_nothing() {
        let at = at("small");
        // No item is even asked for.
        let quiet = |tool: &str, input: Value| {
            let p = json!({"tool_name": tool, "tool_input": input});
            before_edit(&p, &at.repo, || panic!("asked"), &at.backlog)
        };
        for (tool, input) in [
            ("Read", json!({"file_path": "src/App.tsx"})),
            (
                "Write",
                json!({"file_path": "src/api.ts", "content": "<p>"}),
            ),
            (
                "Write",
                json!({"file_path": "src/A.test.tsx", "content": "<p>"}),
            ),
            (
                "Edit",
                json!({"file_path": "src/App.tsx", "old_string": "a", "new_string": "b"}),
            ),
            ("Edit", json!({"file_path": 3})),
            ("Bash", json!({"command": "ls"})),
        ] {
            assert_eq!(quiet(tool, input.clone()), None, "{tool} {input}");
        }
        let skip = NewStep {
            kind: StepKind::Mockup,
            outcome: StepOutcome::Skipped,
            note: "small fix: an icon".into(),
            ..Default::default()
        };
        let id = at.item.id;
        at.backlog
            .record_step(id, &skip, "claude", None, 2)
            .unwrap();
        assert_eq!(at.write("src/Icon.tsx", "<svg />"), None);
    }

    #[test]
    fn only_this_items_own_repository_counts() {
        let mut at = at("other");
        let p = json!({"tool_name": "Write", "tool_input": {"file_path": at.repo.join("src/A.tsx"), "content": "<p>"}});
        assert_eq!(before_edit(&p, &at.repo, || None, &at.backlog), None);
        let root = at.item.project.replace("/elsewhere".into());
        assert_eq!(at.write("src/A.tsx", "<p>"), None);
        at.item.project = root;
        // Another daemon's item by the same number.
        at.item.created = 99;
        assert_eq!(at.write("src/A.tsx", "<p>"), None);
        at.item.created = 1;
        // A subagent's counts, and its parent hears of it.
        let input = json!({"file_path": at.repo.join("src/A.tsx"), "content": "<p>"});
        assert_eq!(at.edit("Write", input, json!({"agent_id": "sub"})), None);
        assert!(at.backlog.draws_ui(at.item.id));
        assert!(at.write("src/B.tsx", "<p>").is_some());
    }

    #[test]
    fn a_stop_sees_what_a_shell_wrote() {
        let at = at("stop");
        let since = || drew_since(&at.item, &at.repo, &at.backlog);
        assert!(!since());
        std::fs::write(
            at.repo.join("src/App.tsx"),
            "export const App = () => <p>a</p>;\n",
        )
        .unwrap();
        std::fs::write(at.repo.join("src/api.ts"), "<p>".repeat(90)).unwrap();
        assert!(!since(), "a few elements");
        std::fs::write(at.repo.join("src/Alerts.tsx"), "<main />").unwrap();
        assert!(since(), "not committed yet");
        assert!(at.backlog.draws_ui(at.item.id), "kept");

        let at = self::at("committed");
        std::fs::write(at.repo.join("src/App.tsx"), "<li>a</li>\n".repeat(30)).unwrap();
        git(&at.repo, &["commit", "-qam", "two"]);
        assert!(drew_since(&at.item, &at.repo, &at.backlog));

        let at = self::at("main");
        git(&at.repo, &["checkout", "-q", "main"]);
        std::fs::write(at.repo.join("src/Alerts.tsx"), "<main />").unwrap();
        assert!(!drew_since(&at.item, &at.repo, &at.backlog), "anyone's");
    }
}
