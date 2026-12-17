//! Updating automatically (backlog #377, #473): with `follow_main` on (shown as
//! "Automatically update"), a stable, edge or source install brings itself up to
//! date and hands the daemon to the new binary (ADR-0006), so sessions carry on.
//! The work (downloading a release, or pulling and building the checkout) is the
//! binary's `follow` module, which
//! runs beside the daemon as autoweb does; this side keeps the setting, what
//! that work last reported, and a nudge for when the supervisor sees a merge.

use crate::Registry;
use crate::context::Peer;
use anyhow::{Context, Result, bail};
use std::sync::Mutex;
use valkyrie_proto::{FollowMainState, Reply};

/// The setting, and the environment variable that overrides it for one run.
pub const KEY: &str = "follow_main";
pub const ENV: &str = "VALK_FOLLOW_MAIN";

/// Whether `follow_main` is on. Off unless the file (or `$VALK_FOLLOW_MAIN`)
/// says `on` or `true`: it rebuilds and restarts things, so it's asked for.
pub fn on() -> bool {
    let yes = |v: &str| matches!(v.trim().trim_matches('"'), "true" | "on");
    match std::env::var(ENV) {
        Ok(v) => yes(&v),
        Err(_) => valkyrie_proto::setting(KEY).is_some_and(|v| yes(&v)),
    }
}

struct Report {
    install: Option<&'static str>,
    status: Option<String>,
}

static REPORT: Mutex<Report> = Mutex::new(Report {
    install: None,
    status: None,
});

static NUDGE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// How this install updates (`stable`, `edge` or `source`), said once at start by
/// the keeper; none (the default) refuses the setting.
pub fn set_install(install: Option<&'static str>) {
    REPORT.lock().unwrap_or_else(|e| e.into_inner()).install = install;
}

/// What the keeper did last, or waits for, in one line.
pub fn report(status: impl Into<String>) {
    REPORT.lock().unwrap_or_else(|e| e.into_inner()).status = Some(status.into());
}

/// Wakes the keeper now instead of at its next look: a pull request merged.
pub fn nudge() {
    NUDGE.notify_one();
}

/// Resolves at the next `nudge` (or at once, for one that came while nobody
/// waited).
pub async fn nudged() {
    NUDGE.notified().await
}

pub fn state() -> FollowMainState {
    let report = REPORT.lock().unwrap_or_else(|e| e.into_inner());
    FollowMainState {
        on: on(),
        install: report.install.map(str::to_owned),
        status: report.status.clone(),
    }
}

impl Registry {
    /// `ClientMsg::FollowMain`: asks or sets `follow_main`.
    pub(crate) fn follow_main(&self, on: Option<bool>, peer: Option<Peer>) -> Result<Reply> {
        if let Some(on) = on {
            self.caller(peer)
                .vouch("turning automatic updates on or off")?;
            if on && state().install.is_none() {
                bail!(
                    "only the daemon serving this machine updates itself, and not \
                     on Windows; `valk upgrade` updates by hand"
                );
            }
            valkyrie_proto::set_setting(KEY, if on { "on" } else { "off" })
                .context("couldn't save the setting in settings.toml")?;
            nudge();
        }
        Ok(Reply::FollowMain { state: state() })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// Backlog #377: `follow_main` is off until the user turns it on, an agent
    /// can only ask, and a daemon that can't follow (no install said) refuses.
    #[test]
    fn only_the_user_turns_follow_main_on_and_only_where_it_can_follow() {
        use crate::context::{AS_CALLER, Caller};
        const CHILD: &str = "VALK_TEST_FOLLOW_CHILD";
        let name = "follow::tests::only_the_user_turns_follow_main_on_and_only_where_it_can_follow";
        let dir = match std::env::var_os(CHILD) {
            Some(_) => PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()),
            None => std::env::temp_dir().join(format!("valk-377-{}", std::process::id())),
        };
        if std::env::var_os(CHILD).is_none() {
            // The config dir and the report are the process's: run alone.
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("valkyrie")).unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("XDG_CONFIG_HOME", &dir)
                .env_remove(ENV)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success(),
                "{said}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                said.contains("1 passed"),
                "the child didn't run the test: {said}"
            );
            return;
        }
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
        let state = |r: Result<Reply>| match r.unwrap() {
            Reply::FollowMain { state } => state,
            other => panic!("{other:?}"),
        };
        let as_caller = |agent: Option<&str>| {
            let agent = agent.map(str::to_string);
            AS_CALLER.with(|c| {
                *c.borrow_mut() = Some(Box::new(move || Caller {
                    agent: agent.clone(),
                    session: None,
                    bridge: false,
                    desktop: false,
                }))
            });
        };

        as_caller(None);
        assert!(
            !state(registry.follow_main(None, None)).on,
            "off by default"
        );
        let refused = registry.follow_main(Some(true), None).unwrap_err();
        assert!(
            format!("{refused:#}").contains("updates itself"),
            "{refused:#}"
        );

        set_install(Some("source"));
        as_caller(Some("claude"));
        let refused = registry.follow_main(Some(true), None).unwrap_err();
        assert!(
            format!("{refused:#}").contains("for the user"),
            "{refused:#}"
        );
        assert!(!on());

        as_caller(None);
        let now = state(registry.follow_main(Some(true), None));
        assert!(now.on && on());
        assert_eq!(now.install.as_deref(), Some("source"));
        report("building abc1234");
        let now = state(registry.follow_main(Some(false), None));
        assert!(!now.on);
        assert_eq!(now.status.as_deref(), Some("building abc1234"));
        let file = std::fs::read_to_string(dir.join("valkyrie/settings.toml")).unwrap();
        assert!(file.contains("follow_main = off"), "{file}");
    }
}
