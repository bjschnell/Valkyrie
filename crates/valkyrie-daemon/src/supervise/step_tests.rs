//! Each step the supervisor can take on a red or conflicting pull request:
//! offered, taken (by the user, or by a policy) and refused, with a stand-in
//! `gh` and model on `PATH`.

use super::*;
use crate::context::{AS_CALLER, Caller};
use crate::session::Session;
use crate::work::PrLookup;
use std::sync::{Arc, Mutex};
use valkyrie_proto::{ItemChange, NewItem, ReviewAction, Size, SpawnSpec};

const DIR: &str = "VALK_TEST_STEPS";
/// What the stand-in answers `gh` with is in files in the test's folder; each
/// call is a line in `calls`.
const GH: &str = r#"#!/bin/sh
d=$(dirname "$0")/..
echo "$*" >> "$d/calls"
[ -f "$d/gh-fails" ] && { echo "gh: not logged in" >&2; exit 1; }
case "$1 $2 $4" in
  "pr view "*) cat "$d/changed" ;;
  "api "*) cat "$d/passed" ;;
  "run view --log-failed") cat "$d/log-$3" ;;
  "run view "*) cat "$d/attempt-$3" ;;
  "run rerun "*) ;;
  "slow "*) exec sleep 30 ;;
  *) exit 1 ;;
esac
"#;
/// The model: keeps what it's asked in `asked`, and says what `answer` holds.
const MODEL: &str = r#"#!/bin/sh
d=$(dirname "$0")/..
cat >> "$d/asked"
cat "$d/answer"
"#;

/// The folder of the test `name`, run alone: `gh` and the model are found by the
/// environment, which the other tests share. `None` in the run that started it,
/// once it has passed.
fn alone(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = std::env::var_os(DIR) {
        return Some(dir.into());
    }
    let dir = std::env::temp_dir().join(format!("valk-steps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    for (program, body) in [("gh", GH), ("model", MODEL)] {
        let path = dir.join("bin").join(program);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([&format!("supervise::step_tests::{name}"), "--exact"])
        .env_clear()
        .env("PATH", format!("{}:{path}", dir.join("bin").display()))
        .env("VALK_EXTRACTOR", dir.join("bin/model"))
        .env("HOME", dir.join("nohome"))
        .env(DIR, &dir);
    // So a coverage run counts it.
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        child.env("LLVM_PROFILE_FILE", profile);
    }
    let out = child.output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}{err}");
    assert!(said.contains("1 passed"), "it didn't run: {said}");
    None
}

fn as_caller(agent: Option<&'static str>) {
    AS_CALLER.with(|c| {
        *c.borrow_mut() = Some(Box::new(move || Caller {
            agent: agent.map(str::to_owned),
            session: None,
            bridge: false,
            desktop: false,
        }))
    });
}

/// A daemon over one repository, asked things by the user.
struct World {
    dir: PathBuf,
    registry: Arc<Registry>,
    root: PathBuf,
    /// What the poll reads of each pull request.
    prs: Arc<Mutex<HashMap<String, Pr>>>,
}

/// A session on a pull request of its own.
struct Piece {
    session: Arc<Session>,
    id: SessionId,
    url: String,
    /// What was typed into it.
    typed: PathBuf,
}

impl World {
    fn new(dir: PathBuf) -> World {
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status();
        assert!(git.unwrap().success());
        let (registry, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        registry.supervisor.locked().context_on = Some(|| true);
        as_caller(None);
        let w = World {
            root: project::root(&dir),
            registry,
            prs: Arc::default(),
            dir,
        };
        for (file, text) in [("changed", "src/a.rs\n"), ("passed", ""), ("answer", "")] {
            w.put(file, text);
        }
        for run in [7, 8] {
            w.put(&format!("attempt-{run}"), "1\n");
            w.put(&format!("log-{run}"), "test\tstep\tsomething broke\n");
        }
        w
    }

    fn put(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap_or_default()
    }

    /// The calls to `gh` that start with `what`.
    fn calls(&self, what: &str) -> Vec<String> {
        let all = self.read("calls");
        let some = all.lines().filter(|l| l.starts_with(what));
        some.map(str::to_owned).collect()
    }

    /// A stand-in agent at rest, with a pull request.
    fn piece(&self, n: u32) -> Piece {
        let p = self.program(n);
        p.session.as_agent("claude");
        p
    }

    /// A program an agent opened, with a pull request; what's typed is kept.
    fn program(&self, n: u32) -> Piece {
        self.program_of(n, "claude")
    }

    fn program_of(&self, n: u32, agent: &str) -> Piece {
        let typed = self.dir.join(format!("typed-{n}"));
        let take = format!("stty raw -echo; exec cat > {}", typed.display());
        let spec = SpawnSpec {
            command: vec!["sh".into(), "-c".into(), take],
            cwd: Some(self.dir.clone()),
            size: Size { cols: 80, rows: 10 },
            ..Default::default()
        };
        let Reply::Session { info } = crate::spawn(&self.registry, spec).unwrap() else {
            panic!("no session");
        };
        let url = format!("https://github.com/o/r/pull/{n}");
        let item = self.item(&format!("item {n}"), ItemKind::Feature);
        let b = self.registry.backlog.locked();
        let boot = self.registry.boot;
        b.taken(
            item,
            info.id,
            boot,
            &[],
            Some("feat/x"),
            Some(&url),
            None,
            1,
        )
        .unwrap();
        let session = self.registry.get(info.id).unwrap();
        session.driven_by(agent);
        Piece {
            session,
            id: info.id,
            url,
            typed,
        }
    }

    fn item(&self, title: &str, kind: ItemKind) -> u32 {
        let b = self.registry.backlog.locked();
        let new = NewItem {
            title: title.into(),
            cwd: Some(self.dir.clone()),
            kind,
            ..Default::default()
        };
        let item = b.add(&new, "human", 1).unwrap();
        let status = ItemStatus::Open;
        b.change(item.id, &ItemChange::Status { status }, 1)
            .unwrap();
        item.id
    }

    fn policy(&self, body: &str) -> u32 {
        let new = NewDecision {
            cwd: self.root.clone(),
            title: "How far".into(),
            body: body.into(),
            kind: DecisionKind::Policy,
            propose: true,
            supersedes: None,
            review_every: None,
            session: None,
            scope: None,
        };
        let store = self.registry.context.locked();
        let d = store.decide(&new, Provenance::default(), now()).unwrap();
        store
            .review(&self.root, d.id, &ReviewAction::Accept, None, None, now())
            .unwrap();
        d.id
    }

    /// The poll reads `p`'s pull request as `failed` at `head`; what its row shows.
    async fn red(&self, p: &Piece, head: &str, failed: &[Check]) -> Option<Flag> {
        self.poll(p, head, failed, None).await
    }

    async fn poll(
        &self,
        p: &Piece,
        head: &str,
        failed: &[Check],
        conflicts: Option<&str>,
    ) -> Option<Flag> {
        let pr = Pr::Open {
            url: p.url.clone(),
            failed: failed.to_vec(),
            conflicts: conflicts.map(str::to_owned),
            head: head.into(),
            settled: true,
            author: String::new(),
        };
        // Only this one: the others' would be flagged again.
        *self.prs.lock().unwrap() = HashMap::from([(p.url.clone(), pr)]);
        let prs = self.prs.clone();
        let lookup: PrLookup =
            Arc::new(move |_, url| prs.lock().unwrap().get(url).cloned().unwrap_or(Pr::Unknown));
        self.registry.ship_merged_prs(lookup).await;
        self.registry.flag_of(&p.session, p.id)
    }

    /// The step offered on `p`, red at `head`.
    async fn offered(&self, p: &Piece, head: &str, failed: &[Check]) -> (u64, Step) {
        let flag = self.red(p, head, failed).await.expect("a flag");
        assert!(!flag.working && flag.pr == p.url, "{flag:?}");
        (flag.seq, flag.step.expect("a step"))
    }

    async fn take(&self, p: &Piece, seq: u64, action: StepAction) -> Result<String> {
        match self.registry.take_step(p.id, seq, action, None).await? {
            Reply::StepTaken { said } => Ok(said),
            other => panic!("{other:?}"),
        }
    }

    async fn refused(&self, p: &Piece, seq: u64, action: StepAction) -> String {
        format!("{:#}", self.take(p, seq, action).await.unwrap_err())
    }

    /// The steps recorded: what was offered, taken, and by which policy.
    fn recorded(&self) -> Vec<(StepAction, StepAction, Option<u32>)> {
        let store = self.registry.context.locked();
        let steps = store.steps(&self.root, now());
        steps
            .iter()
            .map(|r| (r.offered, r.taken, r.policy))
            .collect()
    }
}

impl Piece {
    /// The agent is prompted and stops, so a flag can show again.
    fn turn(&self) {
        for event in ["UserPromptSubmit", "Stop"] {
            let payload = json!({"hook_event_name": event, "prompt": "go on"});
            self.session.hook("claude", 1, payload);
        }
    }

    /// Waits for `want` to be typed into it.
    async fn heard(&self, want: &str) {
        let mut typed = String::new();
        for _ in 0..500 {
            typed = std::fs::read_to_string(&self.typed).unwrap_or_default();
            if typed.contains(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never typed {want:?}: {typed:?}");
    }
}

impl Drop for Piece {
    fn drop(&mut self) {
        self.session.kill();
    }
}

fn now() -> u64 {
    crate::session::now_ms() / 1000
}

fn check(name: &str, run: Option<u64>) -> Check {
    Check {
        name: name.into(),
        url: String::new(),
        run,
        cancelled: false,
    }
}

fn cancelled(name: &str, run: u64) -> Check {
    Check {
        cancelled: true,
        ..check(name, Some(run))
    }
}

/// A log line of the job `test` that panicked at `at`.
fn panicked(at: &str) -> String {
    format!("test\tstep\tthread 'x' panicked at {at}:9:\n")
}

/// A failure an open bug names is rerun, once a commit, and the agent isn't woken.
#[tokio::test]
async fn a_known_flake_is_rerun_once_a_commit() {
    let Some(dir) = alone("a_known_flake_is_rerun_once_a_commit") else {
        return;
    };
    let w = World::new(dir);
    let bug = w.item("Flaky: src/pty.rs:412", ItemKind::Bug);
    w.put("log-7", &panicked("src/pty.rs:412"));
    let p = w.piece(1);
    let failed = [
        check("ci / test", Some(7)),
        check("ci / test", Some(7)),
        check("ci / lint", Some(8)),
    ];
    w.put("passed", "build\nlint\n");
    let (seq, step) = w.offered(&p, "h1", &failed).await;
    assert_eq!(step.action, StepAction::Rerun);
    assert_eq!(step.alt, Some(StepAction::CiFix));
    let why = format!(
        "ci / test matches #{bug}; ci / test matches #{bug}; \
         ci / lint passed on another run of this commit"
    );
    assert_eq!(step.why, why);
    assert_eq!(w.read("asked"), "", "the rules placed it");
    assert!(w.calls("run rerun").is_empty(), "offered, not taken");

    // Someone else's to take, a step that isn't offered, an older flag.
    as_caller(Some("claude"));
    assert!(
        w.refused(&p, seq, StepAction::Rerun)
            .await
            .contains("for the user")
    );
    as_caller(None);
    let not = w.refused(&p, seq, StepAction::MergeBase).await;
    assert!(not.contains("merge-base isn't offered"), "{not}");
    let old = w.refused(&p, seq - 1, StepAction::Rerun).await;
    assert!(old.contains("has moved on since"), "{old}");
    assert!(w.recorded().is_empty());

    let said = w.take(&p, seq, StepAction::Rerun).await.unwrap();
    assert_eq!(said, "reran the failed jobs of run 7, 8");
    assert_eq!(
        w.calls("run rerun"),
        ["run rerun 7 --failed", "run rerun 8 --failed"]
    );
    assert_eq!(w.recorded(), [(StepAction::Rerun, StepAction::Rerun, None)]);
    let steps = w.registry.context.locked().steps(&w.root, now());
    assert!(steps[0].features.is_some(), "kept to learn from");
    // Dealt with: off the user's queue, and nothing left to take.
    assert!(p.session.info().status.seen);
    assert_eq!(w.registry.flag_of(&p.session, p.id).unwrap().step, None);
    assert!(
        w.refused(&p, seq, StepAction::Rerun)
            .await
            .contains("has moved on")
    );

    // Red again on the same commit: rerunning it didn't help.
    p.turn();
    let (seq, step) = w.offered(&p, "h1", &failed).await;
    assert_eq!((step.action, step.alt), (StepAction::CiFix, None));
    assert!(step.why.ends_with("was rerun once already"), "{}", step.why);
    assert!(
        w.refused(&p, seq, StepAction::Rerun)
            .await
            .contains("isn't offered")
    );
    // A new push may be rerun again.
    p.turn();
    let (_, step) = w.offered(&p, "h2", &failed).await;
    assert_eq!(step.action, StepAction::Rerun);
}

/// A failure in what the pull request changes is the agent's to fix, or the
/// user's to leave.
#[tokio::test]
async fn a_real_failure_wakes_the_agent_or_is_left() {
    let Some(dir) = alone("a_real_failure_wakes_the_agent_or_is_left") else {
        return;
    };
    let w = World::new(dir);
    w.policy("template: ship\nchecks: cargo test --all");
    w.put("log-7", &panicked("src/a.rs:3"));
    let failed = [check("ci / test", Some(7))];
    let p = w.piece(1);
    let (seq, step) = w.offered(&p, "h1", &failed).await;
    assert_eq!((step.action, step.alt), (StepAction::CiFix, None));
    assert_eq!(
        step.why,
        "ci / test fails at src/a.rs:3, which this PR changes"
    );
    let said = w.take(&p, seq, StepAction::CiFix).await.unwrap();
    assert_eq!(
        said,
        format!("asked session {} to fix CI (try 1 of 2)", p.id)
    );
    p.heard("PR #1").await;
    p.heard("cargo test --all").await;
    p.heard("feat/x").await;

    // Its tries are counted by pull request, the user's too.
    p.turn();
    let (seq, _) = w.offered(&p, "h2", &failed).await;
    w.take(&p, seq, StepAction::CiFix).await.unwrap();
    p.turn();
    let (seq, _) = w.offered(&p, "h3", &failed).await;
    let spent = w.refused(&p, seq, StepAction::CiFix).await;
    assert_eq!(
        spent,
        "ci-fix has had its 2 tries on this PR: it's yours now"
    );

    // Left, the flag stays and the offer goes.
    let said = w.take(&p, seq, StepAction::Leave).await.unwrap();
    assert_eq!(said, format!("left session {}'s flag for you", p.id));
    let flag = w.registry.flag_of(&p.session, p.id).unwrap();
    assert_eq!((flag.seq, flag.step), (seq, None));
    let fix = (StepAction::CiFix, StepAction::CiFix, None);
    assert_eq!(
        w.recorded(),
        [fix, fix, (StepAction::CiFix, StepAction::Leave, None)]
    );
    assert!(w.calls("run rerun").is_empty());
}

/// What the rules can't place is the model's to say; without its word it's the
/// agent's to fix, with a rerun as the other choice.
#[tokio::test]
async fn the_model_is_asked_only_what_the_rules_cant_place() {
    let Some(dir) = alone("the_model_is_asked_only_what_the_rules_cant_place") else {
        return;
    };
    let w = World::new(dir);
    let bug = w.item("Runner drops its network", ItemKind::Bug);
    w.item("A feature", ItemKind::Feature);
    w.put("log-7", "test\tstep\tcould not resolve host\ntest\tstep\ttoken=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n");
    w.put("passed", "lint\n");
    let failed = [check("ci / test", Some(7)), check("ci / lint", Some(8))];
    let mut n = 0;
    let mut place = async |answer: &str| {
        n += 1;
        w.put("answer", answer);
        w.offered(&w.piece(n), "h1", &failed).await.1
    };
    let flake = format!(r#"Sure: {{"flake": true, "bug": {bug}, "reason": "network"}}"#);
    let step = place(&flake).await;
    assert_eq!(step.action, StepAction::Rerun);
    assert_eq!(step.why, format!("the model: matches #{bug}: network"));
    let asked = w.read("asked");
    for (has, what) in [
        (true, "could not resolve host"),
        (true, "Runner drops its network"),
        (true, "src/a.rs"),
        // Placed by the rules, not a bug, and a secret.
        (false, "ci / lint"),
        (false, "A feature"),
        (false, "ghp_abcdefghij"),
    ] {
        assert_eq!(asked.contains(what), has, "{what}: {asked}");
    }

    let step = place(r#"{"flake": false, "bug": null, "reason": ""}"#).await;
    assert_eq!((step.action, step.alt), (StepAction::CiFix, None));
    assert_eq!(step.why, "the model: looks real");

    let unplaced = Step {
        action: StepAction::CiFix,
        why: "the rules couldn't place the failure".into(),
        alt: Some(StepAction::Rerun),
        held: None,
    };
    assert_eq!(place("I can't tell.").await, unplaced);
    // It can't run at all.
    w.put("answer", &flake);
    std::fs::rename(w.dir.join("bin/model"), w.dir.join("bin/away")).unwrap();
    assert_eq!(place(&flake).await, unplaced);
    std::fs::rename(w.dir.join("bin/away"), w.dir.join("bin/model")).unwrap();

    // With auto off it isn't asked, and past its calls for the hour it isn't.
    let auto = |mode| crate::extract::set_mode(&w.registry.host.context_dir, mode).unwrap();
    auto(AutoMode::Off);
    let before = w.read("asked").len();
    assert_eq!(place(&flake).await, unplaced);
    assert_eq!(w.read("asked").len(), before);
    auto(AutoMode::default());
    let left = PER_HOUR - w.registry.supervisor.locked().calls.len();
    assert_eq!(left, PER_HOUR - 4, "auto off spends none");
    for _ in 0..left {
        assert_eq!(place(&flake).await.action, StepAction::Rerun);
    }
    let before = w.read("asked").len();
    assert_eq!(place(&flake).await, unplaced);
    assert_eq!(w.read("asked").len(), before);
}

/// The hourly calls come back as they age.
#[test]
fn the_models_calls_are_counted_by_the_hour() {
    let mut sup = Supervisor::default();
    assert_eq!((0..9).filter(|_| sup.room()).count(), PER_HOUR);
    // A machine up for less than an hour has no such time to put here.
    if let Some(old) = Instant::now().checked_sub(Duration::from_secs(3601)) {
        sup.calls[0] = old;
        assert!(sup.room() && !sup.room());
    }
}

/// Once there are enough of the user's answers, they say which it is, not the
/// rules: this failure is in the diff, and every one like it was rerun.
#[tokio::test]
async fn the_users_own_answers_come_before_the_rules() {
    let Some(dir) = alone("the_users_own_answers_come_before_the_rules") else {
        return;
    };
    let w = World::new(dir);
    for i in 0..flaketree::MIN_EXAMPLES as u64 {
        let touches_diff = i % 2 == 0;
        let record = steps::Record {
            at: now(),
            session: format!("s{i}"),
            trigger: Trigger::Red,
            offered: StepAction::CiFix,
            taken: match touches_diff {
                true => StepAction::Rerun,
                false => StepAction::CiFix,
            },
            pr: format!("https://github.com/o/r/pull/9{i}"),
            policy: None,
            features: Some(Features {
                touches_diff,
                ..Features::default()
            }),
            via: steps::Via::Item,
        };
        let store = w.registry.context.locked();
        store.record_step(&w.root, &record, now()).unwrap();
    }
    w.put("log-7", &panicked("src/a.rs:3"));
    let failed = [check("ci / test", Some(7))];
    let (_, step) = w.offered(&w.piece(1), "h1", &failed).await;
    assert_eq!(step.action, StepAction::Rerun, "{}", step.why);
    w.put("log-7", &panicked("src/b.rs:3"));
    let (_, step) = w.offered(&w.piece(2), "h1", &failed).await;
    assert_eq!(step.action, StepAction::CiFix, "{}", step.why);
    assert_eq!(w.read("asked"), "");
}

/// A rerun that `gh` refuses, or that someone did first, says so and changes
/// nothing: the step is still there to take.
#[tokio::test]
async fn a_rerun_that_cant_be_done_is_still_offered() {
    let Some(dir) = alone("a_rerun_that_cant_be_done_is_still_offered") else {
        return;
    };
    let w = World::new(dir);
    w.put("passed", "test\n");
    let p = w.piece(1);
    let failed = [check("ci / test", Some(7))];
    let (seq, step) = w.offered(&p, "h1", &failed).await;
    assert_eq!(step.action, StepAction::Rerun);
    w.put("gh-fails", "");
    let why = w.refused(&p, seq, StepAction::Rerun).await;
    assert_eq!(why, "gh run rerun 7 failed: gh: not logged in");
    std::fs::remove_file(w.dir.join("gh-fails")).unwrap();
    let flag = w.registry.flag_of(&p.session, p.id).unwrap();
    assert_eq!(flag.step, Some(step));

    // The agent reran it meanwhile.
    w.put("attempt-7", "2\n");
    let why = w.refused(&p, seq, StepAction::Rerun).await;
    assert_eq!(why, "this commit was rerun once already");
    assert!(w.recorded().is_empty());

    // Its other choice is still the user's.
    w.take(&p, seq, StepAction::CiFix).await.unwrap();
    let other = (StepAction::Rerun, StepAction::CiFix, None);
    assert_eq!(w.recorded(), [other]);
}

/// Checks cancelled before they ran say nothing of the code: no log is read and
/// no one asked. They're rerun three times a push, then the fix is the user's.
#[tokio::test]
async fn cancelled_checks_are_rerun_by_the_user_three_times_a_push() {
    let Some(dir) = alone("cancelled_checks_are_rerun_by_the_user_three_times_a_push") else {
        return;
    };
    let w = World::new(dir);
    let p = w.piece(1);
    let failed = [cancelled("ci / mac", 7)];
    for n in 1..=3 {
        let (seq, step) = w.offered(&p, "h1", &failed).await;
        assert_eq!(
            (step.action, step.alt),
            (StepAction::Rerun, Some(StepAction::CiFix))
        );
        let said = w.take(&p, seq, StepAction::Rerun).await.unwrap();
        assert_eq!(
            said,
            format!("reran the cancelled jobs of run 7 (rerun {n} of 3)")
        );
        p.turn();
    }
    let (seq, step) = w.offered(&p, "h1", &failed).await;
    assert_eq!((step.action, step.alt), (StepAction::CiFix, None));
    assert!(
        step.why.contains("rerun 3 times on this push"),
        "{}",
        step.why
    );
    w.take(&p, seq, StepAction::Leave).await.unwrap();
    p.turn();
    assert_eq!(
        w.offered(&p, "h2", &failed).await.1.action,
        StepAction::Rerun
    );
    assert_eq!(w.calls("").len(), 3, "only the reruns: {}", w.read("calls"));
}

/// However often the poll reads a failure, a policy acts on it once (backlog #800):
/// after its rerun, the old result is still what GitHub shows for a while, and isn't
/// one to fix. Only the new run's is, once.
#[tokio::test]
async fn a_failure_read_many_times_gets_one_step() {
    let Some(dir) = alone("a_failure_read_many_times_gets_one_step") else {
        return;
    };
    let w = World::new(dir);
    w.policy("template: rerun\non: red");
    w.policy("template: ci-fix\non: red");
    w.put("passed", "test\n");
    let p = w.piece(1);
    let of_job = |job: u64| Check {
        url: format!("https://github.com/o/r/actions/runs/7/job/{job}"),
        ..check("ci / test", Some(7))
    };
    w.red(&p, "h1", &[of_job(1)]).await;
    for _ in 0..4 {
        p.turn();
        let flag = w.red(&p, "h1", &[of_job(1)]).await;
        assert!(flag.is_none(), "the user isn't asked either: {flag:?}");
    }
    p.turn();
    assert_eq!(w.calls("run rerun"), ["run rerun 7 --failed"]);
    assert_eq!(w.recorded().len(), 1, "{:?}", w.recorded());

    // The rerun failed too: a new result, for the agent.
    for _ in 0..5 {
        w.red(&p, "h1", &[of_job(2)]).await;
        p.turn();
    }
    p.heard("ci-fix").await;
    assert_eq!(w.calls("run rerun").len(), 1);
    let taken: Vec<_> = w.recorded().into_iter().map(|(_, t, _)| t).collect();
    assert_eq!(taken, [StepAction::Rerun, StepAction::CiFix]);
}

/// `ci: gh` reruns cancelled checks and fixes red ones without asking; what's
/// past a limit is the user's.
#[tokio::test]
async fn an_accepted_ci_gh_takes_its_steps_and_stops_at_the_limits() {
    let Some(dir) = alone("an_accepted_ci_gh_takes_its_steps_and_stops_at_the_limits") else {
        return;
    };
    let w = World::new(dir);
    let ci = w.policy("template: ship\nci: gh");
    let p = w.piece(1);
    let failed = [cancelled("ci / mac", 7)];
    for n in 1..=3 {
        let flag = w.red(&p, "h1", &failed).await.unwrap();
        assert!(flag.step.is_none() && !flag.working, "{n}: {flag:?}");
        assert!(p.session.info().status.seen, "no need of the user");
        assert_eq!(w.calls("run rerun").len(), n);
        p.turn();
    }
    let flag = w.red(&p, "h1", &failed).await.unwrap();
    assert_eq!(flag.step.unwrap().action, StepAction::CiFix);
    let auto = (StepAction::Rerun, StepAction::Rerun, Some(ci));
    assert_eq!(w.recorded(), [auto, auto, auto]);

    // A rerun of what did run is the user's: only cancelled ones are its own.
    let q = w.piece(2);
    w.put("passed", "test\n");
    let (_, step) = w.offered(&q, "h1", &[check("ci / test", Some(7))]).await;
    assert_eq!(step.action, StepAction::Rerun);
    assert_eq!(w.calls("run rerun").len(), 3);

    // With Context off no policy acts, and none does twice on one commit.
    let bamboo = [check("bamboo", None)];
    w.registry.supervisor.locked().context_on = Some(|| false);
    let r = w.piece(3);
    let (_, step) = w.offered(&r, "h1", &bamboo).await;
    assert_eq!(step.action, StepAction::CiFix);
    assert_eq!(
        step.why,
        "a failed check isn't GitHub Actions, so it can't be rerun"
    );
    w.registry.supervisor.locked().context_on = Some(|| true);
    r.turn();
    let taken = w.red(&r, "h1", &bamboo).await.unwrap();
    assert!(taken.step.is_none() && !taken.working, "{taken:?}");
    r.heard("ci-fix").await;
    r.turn();
    let (_, step) = w.offered(&r, "h1", &bamboo).await;
    assert_eq!(step.action, StepAction::CiFix);
}

/// A shell an agent opened shows the flag, but neither a policy nor the user has
/// a prompt typed into it (backlog #645).
#[tokio::test]
async fn a_step_isnt_typed_into_a_shell_an_agent_opened() {
    let Some(dir) = alone("a_step_isnt_typed_into_a_shell_an_agent_opened") else {
        return;
    };
    let w = World::new(dir);
    w.policy("template: merge-base\non: conflicting");
    let p = w.program(1);
    let flag = w.poll(&p, "h1", &[], Some("main")).await.unwrap();
    assert_eq!(flag.step.unwrap().action, StepAction::MergeBase);
    let why = w.refused(&p, flag.seq, StepAction::MergeBase).await;
    assert_eq!(why, format!("no agent runs in session {}", p.id));
    // Past when a prompt and its Enter would have landed.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(std::fs::read_to_string(&p.typed).unwrap_or_default(), "");
    assert!(w.recorded().is_empty());
    w.take(&p, flag.seq, StepAction::Leave).await.unwrap();
}

/// Low on memory, a policy doesn't wake an agent. The user still can.
#[tokio::test]
async fn a_policy_wakes_no_agent_while_memory_is_low() {
    let Some(dir) = alone("a_policy_wakes_no_agent_while_memory_is_low") else {
        return;
    };
    let w = World::new(dir);
    let id = w.policy("template: merge-base\non: conflicting");
    let gb = 1_000_000_000;
    let reading = crate::memory::Reading {
        available: gb,
        total: 32 * gb,
    };
    w.registry.memory.locked().test = Some((reading, 4 * gb));
    let p = w.piece(1);
    let flag = w.poll(&p, "h1", &[], Some("main")).await.unwrap();
    assert_eq!(flag.step.unwrap().action, StepAction::MergeBase);
    assert_eq!(std::fs::read_to_string(&p.typed).unwrap_or_default(), "");
    let said = w.take(&p, flag.seq, StepAction::MergeBase).await.unwrap();
    assert_eq!(said, format!("asked session {} to merge main in", p.id));
    p.heard("Merge `main` into your branch").await;

    w.registry.memory.locked().test = None;
    let q = w.piece(2);
    let flag = w.poll(&q, "h1", &[], Some("main")).await.unwrap();
    assert!(flag.step.is_none() && !flag.working, "{flag:?}");
    q.heard("PR #2 conflicts with `main`").await;
    let step = StepAction::MergeBase;
    assert_eq!(w.recorded(), [(step, step, None), (step, step, Some(id))]);

    // A session that ended before the poll could judge its step counts for nothing.
    q.session.kill();
    for _ in 0..500 {
        if q.session.exited() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(w.registry.supervisor.locked().taken.len(), 1);
    w.poll(&q, "h2", &[], None).await;
    assert!(w.registry.supervisor.locked().taken.is_empty());
    let outcomes = w.registry.context.locked().outcomes(&w.root, now());
    assert!(outcomes.is_empty(), "{outcomes:?}");
}

/// The week's quota spent, a policy wakes no agent: its step shows as held, and is
/// the user's to take. Once the week resets the policy takes it, unless the pull
/// request moved on (backlog #306).
#[tokio::test]
async fn a_policys_step_waits_for_the_weeks_quota() {
    let Some(dir) = alone("a_policys_step_waits_for_the_weeks_quota") else {
        return;
    };
    let w = World::new(dir);
    let id = w.policy("template: merge-base\non: conflicting");
    let week = |used, resets_at| {
        let limit = valkyrie_proto::QuotaLimit {
            name: "seven_day".into(),
            used,
            resets_at: Some(resets_at),
        };
        let quota = valkyrie_proto::Quota {
            at: now(),
            limits: vec![limit],
        };
        w.registry.quota.send_replace(Some(Arc::new(quota)));
    };
    let resets = now() + 9000;
    let held = |flag: &Option<Flag>| {
        let step = flag.clone().expect("a flag").step.expect("a step");
        assert_eq!(step.action, StepAction::MergeBase);
        step.held.map(|h| (h.why, h.resets_at))
    };
    let full = Some(("the week's quota is at 100%".to_owned(), Some(resets)));
    let typed = |p: &Piece| std::fs::read_to_string(&p.typed).unwrap_or_default();
    let show = |p: &Piece| w.registry.flag_of(&p.session, p.id);
    week(100, resets);

    // Held, and still the user's to take.
    let p = w.piece(1);
    let flag = w.poll(&p, "h1", &[], Some("main")).await;
    assert_eq!(held(&flag), full);
    let seq = flag.unwrap().seq;
    w.take(&p, seq, StepAction::MergeBase).await.unwrap();
    p.heard("Merge `main` into your branch").await;

    // Looked at again it's held still, then taken once the week resets.
    let q = w.piece(2);
    w.poll(&q, "h1", &[], Some("main")).await;
    w.registry.free_held_steps().await;
    assert_eq!(held(&show(&q)), full);
    assert_eq!(typed(&q), "");
    week(100, now() - 1);
    w.registry.free_held_steps().await;
    q.heard("PR #2 conflicts with `main`").await;
    assert_eq!(show(&q).unwrap().step, None);
    let step = StepAction::MergeBase;
    assert_eq!(w.recorded(), [(step, step, None), (step, step, Some(id))]);

    // On another commit by then, it's only offered.
    week(100, resets);
    let r = w.piece(3);
    let flag = w.poll(&r, "h1", &[], Some("main")).await;
    assert_eq!(held(&flag), full);
    w.poll(&r, "h2", &[], Some("main")).await;
    week(3, resets);
    w.registry.free_held_steps().await;
    assert_eq!(held(&show(&r)), None);
    assert_eq!(typed(&r), "");

    // The quota running out marks a step that was only offered.
    week(100, resets);
    w.registry.free_held_steps().await;
    assert_eq!(held(&show(&r)), full);
}

/// A rerun wakes no agent, so the quota doesn't hold it, and neither does Claude's
/// week a Codex agent.
#[tokio::test]
async fn the_weeks_quota_holds_no_rerun_and_no_codex_agent() {
    let Some(dir) = alone("the_weeks_quota_holds_no_rerun_and_no_codex_agent") else {
        return;
    };
    let w = World::new(dir);
    let limit = valkyrie_proto::QuotaLimit {
        name: "seven_day".into(),
        used: 100,
        resets_at: Some(now() + 9000),
    };
    let quota = valkyrie_proto::Quota {
        at: now(),
        limits: vec![limit],
    };
    w.registry.quota.send_replace(Some(Arc::new(quota)));
    let p = w.piece(1);
    let mut cancelled = check("lint", Some(7));
    cancelled.cancelled = true;
    let (_, step) = w.offered(&p, "h1", &[cancelled]).await;
    assert_eq!((step.action, step.held), (StepAction::Rerun, None));

    w.policy("template: merge-base\non: conflicting");
    let q = w.program_of(2, "codex");
    let start = json!({"hook_event_name": "SessionStart", "source": "startup"});
    q.session.hook("codex", 1, start);
    assert!(q.session.runs_agent() && q.session.resting());
    assert_eq!(q.session.agent_behind().as_deref(), Some("codex"));
    w.poll(&q, "h1", &[], Some("main")).await;
    q.heard("PR #2 conflicts with `main`").await;
}

/// Steps offered elsewhere are never a flagged session's to take, whoever asks,
/// and neither is one while the supervisor is still working it out.
#[tokio::test]
async fn a_step_from_elsewhere_or_not_ready_is_refused() {
    let Some(dir) = alone("a_step_from_elsewhere_or_not_ready_is_refused") else {
        return;
    };
    let w = World::new(dir);
    let p = w.piece(1);
    let (seq, step) = w.offered(&p, "h1", &[check("bamboo", None)]).await;
    let offer = w.registry.supervisor.locked().offers[&p.id].clone();
    for (action, why) in [
        (StepAction::Launch, "launch is offered on a ready item"),
        (
            StepAction::Continue,
            "continue is learned from a shipped item",
        ),
        (StepAction::Close, "close is learned from your close-outs"),
        (
            StepAction::Reassign,
            "reassign is offered on a conflict between agents",
        ),
        (
            StepAction::Combine,
            "combine is offered on a conflict between agents",
        ),
        // Nothing on GitHub Actions to rerun.
        (StepAction::Rerun, "a failed check isn't GitHub Actions"),
    ] {
        let run = w.registry.run_step(p.id, &offer, &step, action, seq, None);
        let said = format!("{:#}", run.await.unwrap_err());
        assert!(said.starts_with(why), "{action:?}: {said}");
    }
    let step_now = w
        .registry
        .run_step(p.id, &offer, &step, StepAction::CiFix, seq + 1, None);
    assert!(format!("{:#}", step_now.await.unwrap_err()).contains("has moved on"));
    assert!(w.recorded().is_empty() && w.calls("run rerun").is_empty());

    if let Some(offer) = w.registry.supervisor.locked().offers.get_mut(&p.id) {
        offer.step = None;
    }
    assert!(w.registry.flag_of(&p.session, p.id).unwrap().working);
    let why = w.refused(&p, seq, StepAction::CiFix).await;
    assert!(why.contains("still working out its step"), "{why}");
}

/// Backlog #692: a session blocked over its pull request, by the poll's flag or by
/// a stop `ci-fix` gave up on, rests as it did once that's green, closed or
/// merged, and only then.
#[tokio::test]
async fn a_pr_with_nothing_left_to_fix_unblocks_its_session() {
    use valkyrie_proto::AgentState;
    let Some(dir) = alone("a_pr_with_nothing_left_to_fix_unblocks_its_session") else {
        return;
    };
    let w = World::new(dir);
    let red = [check("bamboo", None)];
    let shows = |p: &Piece| {
        let s = p.session.info().status;
        (s.state, s.summary.unwrap_or_default())
    };
    let stop = |p: &Piece, spent: bool| {
        p.session.hook(
            "claude",
            1,
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"}),
        );
        let mut stop = json!({"hook_event_name": "Stop", "last_assistant_message": "Pushed."});
        if spent {
            stop["valk_ci_fix_spent"] = json!({"pr": p.url, "blocks": 2});
        }
        p.session.hook("claude", 1, stop);
    };
    let rested = (AgentState::ReviewReady, "Pushed.".to_owned());

    let flagged = w.piece(1);
    stop(&flagged, false);
    w.offered(&flagged, "h1", &red).await;
    assert_eq!(shows(&flagged).0, AgentState::Blocked);
    assert!(w.poll(&flagged, "h1", &[], None).await.is_none());
    assert_eq!(shows(&flagged), rested);
    assert!(w.registry.supervisor.locked().offers.is_empty());
    // Red again, it's flagged again.
    w.offered(&flagged, "h2", &red).await;

    let gave_up = w.piece(2);
    stop(&gave_up, true);
    let blocked = (
        AgentState::Blocked,
        "CI still red on PR #2 after 2 fixes".to_owned(),
    );
    w.red(&gave_up, "h1", &red).await;
    assert_eq!(shows(&gave_up), blocked);
    // Another pull request going green is no news here.
    w.registry
        .settle_pr(&Pr::merged("https://github.com/o/r/pull/9"));
    assert_eq!(shows(&gave_up), blocked);
    w.poll(&gave_up, "h1", &[], None).await;
    assert_eq!(shows(&gave_up), rested);

    // Merged: it rests before it's told, so the wrap-up is typed in, not left for a
    // prompt nobody would send.
    stop(&gave_up, true);
    assert_eq!(shows(&gave_up), blocked);
    let lookup: PrLookup = Arc::new(|_, url| Pr::merged(url));
    w.registry.ship_merged_prs(lookup.clone()).await;
    gave_up.heard(&gave_up.url).await;

    // No poll reads this one's: its item has shipped. It's asked about by itself.
    let shipped = w.piece(3);
    w.registry.ship_merged_prs(lookup).await;
    stop(&shipped, true);
    let closed: PrLookup = Arc::new(|_, url| Pr::Closed { url: url.into() });
    w.registry.read_blocked_prs(closed).await;
    assert_eq!(shows(&shipped), rested);
}

/// Backlog #693: offers cross an upgrade. A step worked out is still the user's to
/// take, one left stays left, and one the upgrade cut short is worked out again.
#[tokio::test]
async fn offers_outlive_an_upgrade() {
    let Some(dir) = alone("offers_outlive_an_upgrade") else {
        return;
    };
    let w = World::new(dir);
    let red = [check("bamboo", None)];
    let upgrade = || {
        let mut sup = w.registry.supervisor.locked();
        let saved = serde_json::to_vec(&sup.save_steps()).unwrap();
        sup.offers.clear();
        sup.restore_steps(serde_json::from_slice(&saved).unwrap());
    };
    let p = w.piece(1);
    let (seq, step) = w.offered(&p, "h1", &red).await;
    upgrade();
    let kept = w.registry.flag_of(&p.session, p.id).unwrap();
    assert_eq!((kept.pr, kept.step), (p.url.clone(), Some(step.clone())));

    let sup = &w.registry.supervisor;
    sup.locked().offers.get_mut(&p.id).unwrap().step = None;
    upgrade();
    assert!(w.registry.flag_of(&p.session, p.id).unwrap().working);
    assert_eq!(w.offered(&p, "h1", &red).await, (seq, step));

    w.take(&p, seq, StepAction::Leave).await.unwrap();
    upgrade();
    let left = w.red(&p, "h1", &red).await.unwrap();
    assert!(left.step.is_none() && !left.working, "{left:?}");
}

/// An upgrade keeps what policies did on a pull request, so none repeats itself on
/// the same commit, and the steps still to be judged: one the user overrode before
/// the upgrade counts as that after it (backlog #704).
#[tokio::test]
async fn a_policys_steps_outlive_an_upgrade() {
    let Some(dir) = alone("a_policys_steps_outlive_an_upgrade") else {
        return;
    };
    let w = World::new(dir);
    w.policy("template: merge-base\non: conflicting");
    let p = w.piece(1);
    let flag = w.poll(&p, "h1", &[], Some("main")).await.unwrap();
    assert!(flag.step.is_none() && !flag.working, "{flag:?}");
    p.heard("PR #1 conflicts with `main`").await;
    {
        let mut sup = w.registry.supervisor.locked();
        let saved = serde_json::to_vec(&sup.save_steps()).unwrap();
        sup.automatic.clear();
        sup.taken.clear();
        sup.restore_steps(serde_json::from_slice(&saved).unwrap());
    }
    // The step's own prompt, then the user's.
    p.turn();
    p.turn();
    let saved = serde_json::to_value(p.session.save()).unwrap();
    assert_eq!(saved["said"].as_array().unwrap().len(), 2, "{saved}");

    // Overridden, and conflicting still at the same commit: the user's to take now.
    let flag = w.poll(&p, "h1", &[], Some("main")).await.unwrap();
    assert_eq!(flag.step.unwrap().action, StepAction::MergeBase);
    let outcomes = w.registry.context.locked().outcomes(&w.root, now());
    assert!(
        outcomes.len() == 1 && outcomes[0].overridden,
        "{outcomes:?}"
    );
    assert_eq!(w.recorded().len(), 1);
}

/// What's read of a failure: its own job's lines, the end of a long log, each run
/// once, and whether the job passed before. What can't be read is left out.
#[test]
fn a_failures_log_is_its_own_jobs_and_its_end() {
    let Some(dir) = alone("a_failures_log_is_its_own_jobs_and_its_end") else {
        return;
    };
    let put = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    put("changed", "src/a.rs\nsrc/b.rs\n");
    put("passed", "lint\n");
    // Three bytes a letter, so the cut falls inside one.
    let long = format!("start{}end", "€".repeat(LOG_KEEP));
    put(
        "log-7",
        "test\ts\tmine\nlint\ts\ttheirs\ntest\ts\tmine too\n",
    );
    put("log-8", &long);
    let failed = [
        check("ci / test", Some(7)),
        check("ci / lint", Some(7)),
        check("mac", Some(8)),
        check("gone", Some(9)),
        check("bamboo", None),
    ];
    let url = "https://github.com/o/r/pull/1";
    let read = gather(&dir, url, "abc", &failed);
    assert_eq!(read.changed, ["src/a.rs", "src/b.rs"]);
    let logs: Vec<&str> = read.failures.iter().map(|f| f.log.as_str()).collect();
    assert_eq!(logs[0], "test\ts\tmine\ntest\ts\tmine too");
    assert_eq!(logs[1], "lint\ts\ttheirs");
    assert!(logs[2].starts_with('€') && logs[2].ends_with("€end"));
    assert!((LOG_KEEP - 3..=LOG_KEEP).contains(&logs[2].len()));
    assert_eq!(logs[3..], ["", ""]);
    let passed: Vec<bool> = read.failures.iter().map(|f| f.passed_before).collect();
    assert_eq!(passed, [false, true, false, false, false]);
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert_eq!(calls.matches("run view 7").count(), 1, "{calls}");
    assert!(
        calls.contains("api repos/o/r/commits/abc/check-runs?"),
        "{calls}"
    );

    // No commit known: nothing to ask about it.
    std::fs::remove_file(dir.join("calls")).unwrap();
    assert!(!gather(&dir, url, "", &failed[1..2]).failures[0].passed_before);
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert!(!calls.contains("api"), "{calls}");

    put("gh-fails", "");
    let none = gather(&dir, url, "abc", &failed);
    assert!(none.changed.is_empty() && none.failures.iter().all(|f| f.log.is_empty()));
    // A run that can't be read doesn't count as rerun.
    assert_eq!(run_attempt(&dir, 7), 1);
}

#[test]
fn gh_is_killed_past_its_time_and_may_say_a_lot() {
    let Some(dir) = alone("gh_is_killed_past_its_time_and_may_say_a_lot") else {
        return;
    };
    let from = Instant::now();
    let slow = gh(&dir, &["slow"], Duration::from_millis(200)).unwrap_err();
    assert_eq!(slow.to_string(), "gh took too long");
    assert!(from.elapsed() < Duration::from_secs(10));
    // More than a pipe holds.
    let long = "x".repeat(1 << 20);
    std::fs::write(dir.join("changed"), &long).unwrap();
    assert_eq!(gh(&dir, &["pr", "view"], GH_TIMEOUT).unwrap(), long);
    let nowhere = gh(&dir.join("gone"), &["pr", "view"], GH_TIMEOUT);
    assert_eq!(nowhere.unwrap_err().to_string(), "couldn't run gh");
}
