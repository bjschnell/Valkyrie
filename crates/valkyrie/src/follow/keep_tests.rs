//! The keeper itself: what it does about a merge, with a stand-in daemon and
//! cargo, and a real git checkout.

use super::tests::{push_commit, repos, run};
use super::*;
use crate::alone_tests::{Answer, Heard, Ran, alone, calls, daemon, until};
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use valkyrie_proto::{Reply, SessionInfo};

/// Fails while `$HOME/broken` is there; else makes a new `valk`, as a build does.
const CARGO: &str = r#"echo "in $PWD, target ${CARGO_TARGET_DIR-its own}" >> "$CALLS"
echo "compiling valk"
[ -e "$HOME/broken" ] && exit 1
mkdir -p target/release && echo bin > target/release/valk.new &&
mv target/release/valk.new target/release/valk"#;

/// `body` on its own, with the fake cargo before the real git.
fn keeping(test: &str, env: &[(&str, &str)], body: impl FnOnce(World)) -> Option<Ran> {
    let real = std::env::var("PATH").unwrap_or_default();
    // Before the programs' folder exists: the child puts its own first.
    let mut env = env.to_vec();
    env.push(("REAL_PATH", &real));
    env.push(("CARGO_TARGET_DIR", "/shared"));
    alone(test, &[("cargo", CARGO)], &env, |dir| {
        // SAFETY: nothing else in this process runs yet.
        unsafe {
            std::env::set_var(
                "PATH",
                format!(
                    "{}:{}",
                    dir.join("bin").display(),
                    std::env::var("REAL_PATH").unwrap()
                ),
            )
        };
        std::fs::create_dir_all(dir.join("home")).unwrap();
        valkyrie_proto::private_dir_all(&valkyrie_proto::state_dir()).unwrap();
        let (base, work, clone) = repos("keep");
        body(World {
            dir: dir.to_owned(),
            work,
            clone: clone.canonicalize().unwrap(),
        });
        let _ = std::fs::remove_dir_all(base);
    })
}

struct World {
    dir: PathBuf,
    work: PathBuf,
    clone: PathBuf,
}

impl World {
    fn socket(&self) -> PathBuf {
        self.dir.join("d.sock")
    }

    fn exe(&self) -> PathBuf {
        self.clone.join("target/release/valk")
    }

    /// Starts the keeper, looking at once.
    fn keep(&self) -> tokio::task::JoinHandle<()> {
        follow::nudge();
        tokio::spawn(keep(self.exe(), self.socket()))
    }

    fn broken(&self) -> PathBuf {
        self.dir.join("home/broken")
    }

    fn builds(&self) -> usize {
        let calls = calls(&self.dir);
        calls.iter().filter(|c| c.starts_with("cargo ")).count()
    }
}

fn status() -> String {
    follow::state().status.unwrap_or_default()
}

/// Waits until the keeper's status has `text` in it.
#[track_caller]
fn says(text: &str) {
    until(&format!("status {text:?}; last {:?}", status()), || {
        status().contains(text)
    });
}

fn session(id: u64, state: AgentState) -> SessionInfo {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": "x", "command": ["claude"], "cwd": "/", "pid": 1,
        "created_unix": 0, "title": null, "clients": 0, "exited": null,
        "status": {
            "agent": "claude", "state": state, "ask": null, "summary": null,
            "since_ms": 0, "seq": 0, "seen": false, "hooked": true,
        },
    }))
    .unwrap()
}

/// A daemon with `busy` agents mid-turn beside an idle one. `upgrade`: what it
/// makes of being handed over; and the note waiting for the new image then.
fn serve(
    w: &World,
    busy: Arc<AtomicU8>,
    upgrade: impl Fn() -> Answer + Send + 'static,
) -> (Heard, Arc<Mutex<Option<String>>>) {
    let note = Arc::new(Mutex::new(None));
    let seen = note.clone();
    let heard = daemon(&w.socket(), move |msg| match msg["t"].as_str().unwrap() {
        "list" => {
            let mut sessions = vec![session(1, AgentState::Idle)];
            for i in 0..busy.load(SeqCst) {
                let state = [AgentState::Working, AgentState::Stale][usize::from(i) % 2];
                sessions.push(session(2 + u64::from(i), state));
            }
            Answer::Reply(Reply::Sessions {
                sessions,
                layouts: Vec::new(),
            })
        }
        "notify" => Answer::Reply(Reply::Notified { watchers: 1 }),
        "upgrade" => {
            *seen.lock().unwrap() = std::fs::read_to_string(pending_path()).ok();
            upgrade()
        }
        other => panic!("asked {other}"),
    });
    (heard, note)
}

fn toasts(heard: &Heard) -> Vec<String> {
    let texts = heard.all("notify");
    texts
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_owned())
        .collect()
}

fn on_tokio(body: impl Future<Output = ()>) {
    tokio::runtime::Runtime::new().unwrap().block_on(body)
}

const ON: &[(&str, &str)] = &[(follow::ENV, "on")];

#[test]
fn a_merge_is_built_and_switched_to_once_no_agent_is_mid_turn() {
    let test = concat!(
        module_path!(),
        "::a_merge_is_built_and_switched_to_once_no_agent_is_mid_turn"
    );
    keeping(test, ON, |w| {
        on_tokio(async {
            let busy = Arc::new(AtomicU8::new(2));
            let (heard, note) = serve(&w, busy.clone(), || Answer::HangUp);
            push_commit(&w.work, "merged a PR");
            let commit = git(&w.work, &["rev-parse", "HEAD"]).unwrap();
            let kept = w.keep();
            says(&format!(
                "{} is ready; switching once 2 agents finish",
                short(&commit)
            ));
            busy.store(1, SeqCst);
            says("switching once 1 agent finishes");
            assert!(heard.all("upgrade").is_empty(), "switched under an agent");
            busy.store(0, SeqCst);
            until("the switch", || !heard.all("upgrade").is_empty());
            assert_eq!(heard.all("upgrade")[0]["exe"], w.exe().to_str().unwrap());
            // The daemon notes the request before it answers it, and reads the note
            // only as it answers (#654).
            until("the note", || note.lock().unwrap().is_some());
            assert_eq!(
                note.lock().unwrap().as_deref(),
                Some(format!("{commit}\tmerged a PR\n").as_str())
            );
            says(&format!("switching to {}", short(&commit)));
            // This image is about to be replaced: it does nothing more, and an
            // update raises no notification.
            assert!(!kept.is_finished());
            assert_eq!(toasts(&heard), [""; 0]);
            // In the checkout, into its own target/ whatever the daemon has set.
            assert_eq!(
                calls(&w.dir),
                [
                    "cargo build --release".to_owned(),
                    format!("in {}, target its own", w.clone.display()),
                ]
            );
        })
    });
}

#[test]
fn a_refused_switch_is_said_once_and_not_tried_again() {
    let test = concat!(
        module_path!(),
        "::a_refused_switch_is_said_once_and_not_tried_again"
    );
    keeping(test, ON, |w| {
        on_tokio(async {
            let (heard, _) = serve(&w, Arc::default(), || Answer::Refuse("no handoff"));
            w.keep();
            says("couldn't switch to");
            until("the toast", || !toasts(&heard).is_empty());
            let said = toasts(&heard);
            assert!(
                said[0].starts_with("automatic update: couldn't switch to ")
                    && said[0].ends_with("no handoff; `valk upgrade --local` says more"),
                "{said:?}"
            );
            // The next start must not announce a switch that never happened.
            assert!(!pending_path().exists());
            follow::nudge();
            says("failed before; waiting for the next commit on main");
            assert_eq!(heard.all("upgrade").len(), 1);
            assert_eq!(w.builds(), 1);
            // The next failure is the next toast: the look between raised none.
            push_commit(&w.work, "another");
            follow::nudge();
            until("the next toast", || toasts(&heard).len() == 2);
            assert!(toasts(&heard)[1].contains("couldn't switch to "));
        })
    });
}

#[test]
fn a_failed_build_is_said_and_tried_again_only_when_main_moves() {
    let test = concat!(
        module_path!(),
        "::a_failed_build_is_said_and_tried_again_only_when_main_moves"
    );
    keeping(test, ON, |w| {
        on_tokio(async {
            let (heard, _) = serve(&w, Arc::default(), || Answer::HangUp);
            std::fs::write(w.broken(), "").unwrap();
            w.keep();
            says("failed: cargo build failed; see ");
            until("the toast", || toasts(&heard).len() == 1);
            assert!(toasts(&heard)[0].contains("cargo build failed"));
            assert_eq!(
                std::fs::read_to_string(build_log()).unwrap(),
                "compiling valk\n"
            );
            follow::nudge();
            says("failed before");
            assert_eq!(w.builds(), 1);
            std::fs::remove_file(w.broken()).unwrap();
            push_commit(&w.work, "fixed");
            follow::nudge();
            until("the switch", || !heard.all("upgrade").is_empty());
            assert_eq!(w.builds(), 2);
            assert_eq!(toasts(&heard).len(), 1, "{:?}", toasts(&heard));
        })
    });
}

/// The new image mustn't build again what the old one built before handing over.
#[test]
fn what_was_built_before_the_handoff_isnt_built_again() {
    let test = concat!(
        module_path!(),
        "::what_was_built_before_the_handoff_isnt_built_again"
    );
    keeping(test, ON, |w| {
        on_tokio(async {
            let (heard, _) = serve(&w, Arc::default(), || Answer::HangUp);
            let head = git(&w.clone, &["rev-parse", "HEAD"]).unwrap();
            std::fs::write(built_path(), format!("{head}\n")).unwrap();
            std::fs::create_dir_all(w.exe().parent().unwrap()).unwrap();
            std::fs::write(w.exe(), "bin").unwrap();
            w.keep();
            until("the switch", || !heard.all("upgrade").is_empty());
            assert_eq!(w.builds(), 0);
        })
    });
}

#[test]
fn turning_it_off_calls_off_a_switch_that_waits() {
    let test = concat!(
        module_path!(),
        "::turning_it_off_calls_off_a_switch_that_waits"
    );
    keeping(test, &[], |w| {
        on_tokio(async {
            valkyrie_proto::set_setting(follow::KEY, "on").unwrap();
            // No daemon answers yet: it waits for one rather than switch blind.
            w.keep();
            says("is ready; the daemon didn't answer");
            let (heard, _) = serve(&w, Arc::new(AtomicU8::new(1)), || Answer::HangUp);
            says("switching once 1 agent finishes");
            valkyrie_proto::set_setting(follow::KEY, "off").unwrap();
            says("is ready; off, so not switching");
            follow::nudge();
            until("the next look", || status() == "off");
            assert!(heard.all("upgrade").is_empty());
            assert_eq!(toasts(&heard), [""; 0]);
        })
    });
}

#[test]
fn the_new_image_says_what_it_runs_and_only_once() {
    let test = concat!(
        module_path!(),
        "::the_new_image_says_what_it_runs_and_only_once"
    );
    keeping(test, &[], |w| {
        on_tokio(async {
            std::fs::write(pending_path(), "0123456789abcdef\tmerged a PR\n").unwrap();
            tokio::spawn(keep(w.exe(), w.socket()));
            says("updated; on main 0123456");
            assert!(!pending_path().exists());
            assert_eq!(follow::state().install.as_deref(), Some("source"));
        })
    });
}

#[test]
fn a_binary_outside_a_checkout_is_left_as_it_is() {
    let test = concat!(
        module_path!(),
        "::a_binary_outside_a_checkout_is_left_as_it_is"
    );
    keeping(test, ON, |w| {
        on_tokio(async {
            let (heard, _) = serve(&w, Arc::default(), || Answer::HangUp);
            follow::nudge();
            tokio::spawn(keep(PathBuf::from("/usr/local/bin/valk"), w.socket()));
            until("the toast", || !toasts(&heard).is_empty());
            let why = "/usr/local/bin/valk isn't a checkout's target/release build, so \
                       there's nothing to rebuild";
            assert_eq!(status(), why);
            assert_eq!(toasts(&heard), [format!("automatic update: {why}")]);
            assert_eq!(w.builds(), 0);
        })
    });
}

#[test]
fn a_checkout_it_cant_fast_forward_is_left_alone() {
    let (base, work, clone) = repos("cant");
    let never = |_: &Path| -> Result<(), String> { panic!("built") };
    let look = || source_step(&clone, None, &mut Memo::default(), &never);

    // The user's own commit on main.
    std::fs::write(clone.join("a"), "mine").unwrap();
    run(&clone, &["commit", "--quiet", "-am", "mine"]);
    push_commit(&work, "theirs");
    assert_eq!(
        look(),
        Look::Skip("main has commits origin/main doesn't".into())
    );
    assert_eq!(git(&clone, &["log", "-1", "--format=%s"]).unwrap(), "mine");

    // Nor one on no branch.
    run(&clone, &["checkout", "--quiet", "--detach"]);
    assert_eq!(look(), Look::Skip("the checkout isn't on a branch".into()));
    run(&clone, &["checkout", "--quiet", "main"]);

    // An origin that's away for now passes by itself: said in the status only.
    std::fs::rename(base.join("origin"), base.join("away")).unwrap();
    let Look::Wait(why) = look() else {
        panic!("expected to wait");
    };
    assert!(why.starts_with("couldn't fetch origin: "), "{why}");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn what_a_release_channel_said_is_what_it_does() {
    use update::Edge;
    let commit = || "0123456789".to_owned();
    assert_eq!(
        channel_look("edge", Ok(Edge::Current(commit()))),
        Look::Current(commit())
    );
    assert_eq!(
        channel_look("edge", Ok(Edge::NotUp(commit()))),
        Look::Wait("edge 0123456 is building; its builds aren't up yet".into())
    );
    assert_eq!(
        channel_look("stable", Ok(Edge::NotUp(commit()))),
        Look::Wait("the release 0123456 is building; its builds aren't up yet".into())
    );
    assert_eq!(
        channel_look("stable", Ok(Edge::Failed(commit()))),
        // Said when it failed: the status only (#630).
        Look::Wait("switching to 0123456 failed; waiting for the next release".into())
    );
    let exe = PathBuf::from("/home/me/.local/bin/valk");
    let ready = Edge::Ready {
        exe: exe.clone(),
        commit: commit(),
        tag: "v9.0.0".into(),
    };
    assert_eq!(
        channel_look("stable", Ok(ready)),
        Look::Ready {
            exe,
            commit: commit(),
            subject: Some("v9.0.0".into()),
        }
    );
    // Offline passes by itself: no toast.
    assert_eq!(
        channel_look("stable", Err(anyhow::anyhow!("timed out"))),
        Look::Wait("couldn't reach GitHub's releases: timed out".into())
    );
}

#[test]
fn the_status_names_what_it_runs_by_install() {
    assert_eq!(running("source", "0123456789"), "on main 0123456");
    assert_eq!(running("edge", "0123456789"), "on edge 0123456");
    assert_eq!(
        running("stable", "0123456789"),
        format!("on v{}", update::VERSION)
    );
}
