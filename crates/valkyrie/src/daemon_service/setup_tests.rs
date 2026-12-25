//! Setting the service up and taking it away, on both service managers, with
//! stand-ins for them: what's run, in what order, and that a daemon that's
//! already running is never stopped or started over.

use super::*;
use crate::alone_tests::{Ran, alone, calls, daemon};

/// Logs what it's asked. `$PID`: the service's daemon. `$REFUSE`: a call, as a
/// shell pattern, that fails.
const MANAGER: &str = r#"case "${0##*/} $*" in $REFUSE) echo "no bus" >&2; exit 1;; esac
case "$*" in
  *MainPID*) echo "$PID";;
  print*) [ "$PID" = 0 ] && exit 113; echo "	pid = $PID";;
esac"#;

fn managed(
    test: &str,
    pid: &str,
    refuse: &str,
    body: impl FnOnce(&Path, &tokio::runtime::Runtime),
) -> Option<Ran> {
    let managers = ["systemctl", "launchctl", "loginctl"].map(|m| (m, MANAGER));
    let env = [("PID", pid), ("REFUSE", refuse), ("USER", "nobody-here")];
    alone(test, &managers, &env, |dir| {
        body(dir, &tokio::runtime::Runtime::new().unwrap())
    })
}

const INSTALL: Opts = Opts {
    print: false,
    uninstall: false,
    force: false,
};
const UNINSTALL: Opts = Opts {
    uninstall: true,
    ..INSTALL
};

/// What the managers were told, less what only asks.
fn told(dir: &Path) -> Vec<String> {
    let mut told = calls(dir);
    told.retain(|c| {
        !c.starts_with("loginctl show-user")
            && !c.contains("--property=MainPID")
            && !c.starts_with("launchctl print")
    });
    told
}

/// Nothing that would end the daemon's sessions.
#[track_caller]
fn never_stops(dir: &Path) {
    for call in calls(dir) {
        for word in [
            " stop",
            " restart",
            "--now",
            "bootout",
            "kickstart -k",
            " kill",
        ] {
            assert!(!call.contains(word), "{call}");
        }
    }
}

fn systemd_starts() -> Vec<String> {
    ["daemon-reload", "enable valk", "start valk"]
        .map(|c| format!("systemctl --user {}", c.replace("valk", NAME)))
        .to_vec()
}

#[test]
fn systemd_setup_writes_enables_and_starts_it() {
    let test = concat!(
        module_path!(),
        "::systemd_setup_writes_enables_and_starts_it"
    );
    let ran = managed(test, "0", "", |dir, tokio| {
        let socket = dir.join("d.sock");
        tokio
            .block_on(run_on(Platform::Systemd, &socket, INSTALL))
            .unwrap();
        assert_eq!(told(dir), systemd_starts());
        let file = dir.join(format!("config/systemd/user/{NAME}.service"));
        let unit = std::fs::read_to_string(file).unwrap();
        assert!(unit.starts_with(&format!("# {MARKER}")));
        let words = crate::service::systemd_words(&unit);
        assert_eq!(
            words[1..],
            ["--socket", socket.to_str().unwrap(), "daemon", "--service"]
        );
        // The daemon's folders are this shell's, or it would be a second, empty one.
        assert!(unit.contains(&format!(
            "Environment=\"XDG_STATE_HOME={}\"",
            dir.join("state").display()
        )));
        // The log records full command lines: only the user may read it.
        use std::os::unix::fs::PermissionsExt as _;
        let log = std::fs::metadata(dir.join("state/valkyrie/daemon.log")).unwrap();
        assert_eq!(log.permissions().mode() & 0o777, 0o600);
        // Again, over its own file: no --force needed.
        tokio
            .block_on(run_on(Platform::Systemd, &socket, INSTALL))
            .unwrap();
    });
    if let Some(ran) = ran {
        assert!(ran.out.contains(&format!("started the daemon as {NAME}")));
        assert!(ran.err.contains("warning: linger is off"), "{}", ran.err);
    }
}

#[test]
fn launchd_setup_writes_enables_and_loads_it() {
    let test = concat!(
        module_path!(),
        "::launchd_setup_writes_enables_and_loads_it"
    );
    // An agent that isn't loaded can't be unloaded: no failure.
    let ran = managed(test, "0", "launchctl bootout*", |dir, tokio| {
        let socket = dir.join("d.sock");
        tokio
            .block_on(run_on(Platform::Launchd, &socket, INSTALL))
            .unwrap();
        let file = dir.join(format!("home/Library/LaunchAgents/{NAME}.plist"));
        let (domain, target) = (launchd_domain(), launchd_target());
        assert_eq!(
            told(dir),
            [
                format!("launchctl enable {target}"),
                format!("launchctl bootout {target}"),
                format!("launchctl bootstrap {domain} {}", file.display()),
            ]
        );
        let plist = std::fs::read_to_string(file).unwrap();
        assert_eq!(
            crate::service::launchd_words(&plist)[1..],
            ["--socket", socket.to_str().unwrap(), "daemon", "--service"]
        );
    });
    if let Some(ran) = ran {
        assert!(ran.out.contains(&format!("{NAME} starts at login")));
        assert!(ran.out.contains(&format!("started the daemon as {NAME}")));
        assert!(!ran.err.contains("linger"), "{}", ran.err);
    }
}

/// Starting the service beside a daemon that runs would end its sessions, or
/// fail on its socket.
fn beside_a_running_daemon(test: &str, pid: &str) -> Option<Ran> {
    managed(test, pid, "", |dir, tokio| {
        let socket = dir.join("d.sock");
        daemon(&socket, |msg| panic!("asked {msg}"));
        for platform in [Platform::Systemd, Platform::Launchd] {
            tokio.block_on(run_on(platform, &socket, INSTALL)).unwrap();
        }
        assert_eq!(
            told(dir),
            [
                "systemctl --user daemon-reload".to_owned(),
                format!("systemctl --user enable {NAME}"),
                format!("launchctl enable {}", launchd_target()),
            ]
        );
        never_stops(dir);
    })
}

#[test]
fn a_daemon_outside_the_service_is_left_running() {
    let test = concat!(
        module_path!(),
        "::a_daemon_outside_the_service_is_left_running"
    );
    if let Some(ran) = beside_a_running_daemon(test, "0") {
        assert!(ran.out.contains("so it was left alone"), "{}", ran.out);
        assert!(ran.out.contains("takes over at the next boot"));
        assert!(ran.out.contains("takes over at the next login"));
        assert!(ran.out.contains(&format!(
            "stop it with `pkill -f 'valk --socket {} daemon'`, then systemctl --user start {NAME}",
            ran.dir.join("d.sock").display()
        )));
        assert!(ran.out.contains("then launchctl bootstrap gui/"));
    }
}

#[test]
fn the_services_own_daemon_is_left_running() {
    let test = concat!(module_path!(), "::the_services_own_daemon_is_left_running");
    if let Some(ran) = beside_a_running_daemon(test, "4242") {
        assert!(ran.out.contains(&format!("already runs as {NAME}")));
        assert!(
            ran.out
                .contains(&format!(": systemctl --user restart {NAME}"))
        );
        assert!(ran.out.contains(": launchctl kickstart -k gui/"));
    }
}

#[test]
fn uninstall_keeps_the_daemon_it_started_running() {
    let test = concat!(
        module_path!(),
        "::uninstall_keeps_the_daemon_it_started_running"
    );
    let ran = managed(test, "4242", "", |dir, tokio| {
        let socket = dir.join("d.sock");
        for platform in [Platform::Systemd, Platform::Launchd] {
            // Nothing to take away yet.
            tokio
                .block_on(run_on(platform, &socket, UNINSTALL))
                .unwrap();
            assert_eq!(told(dir), [""; 0]);
        }
        for (platform, says) in [
            (
                Platform::Systemd,
                vec![
                    format!("systemctl --user disable {NAME}"),
                    "systemctl --user daemon-reload".into(),
                ],
            ),
            (
                Platform::Launchd,
                vec![format!("launchctl disable {}", launchd_target())],
            ),
        ] {
            let file = platform.file();
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "x").unwrap();
            let before = told(dir).len();
            let print = Opts {
                print: true,
                ..UNINSTALL
            };
            tokio.block_on(run_on(platform, &socket, print)).unwrap();
            assert!(file.exists() && told(dir).len() == before, "only printed");
            tokio
                .block_on(run_on(platform, &socket, UNINSTALL))
                .unwrap();
            assert!(!file.exists());
            assert_eq!(told(dir)[before..], says);
        }
        never_stops(dir);
    });
    if let Some(ran) = ran {
        assert!(ran.out.contains(&format!("{NAME} isn't installed")));
        assert!(ran.out.contains("keeps running, with its sessions"));
        assert!(ran.out.contains("won't start again at boot"));
        assert!(ran.out.contains("won't start again at login"));
    }
}

#[test]
fn a_service_manager_that_refuses_is_quoted() {
    let test = concat!(module_path!(), "::a_service_manager_that_refuses_is_quoted");
    managed(test, "0", "systemctl --user *able*", |dir, tokio| {
        let socket = dir.join("d.sock");
        let refused = |opts| {
            let ran = tokio.block_on(run_on(Platform::Systemd, &socket, opts));
            ran.unwrap_err().to_string()
        };
        assert_eq!(
            refused(INSTALL),
            format!("systemctl --user enable {NAME}: no bus")
        );
        assert!(!told(dir).contains(&systemd_starts()[2]), "started anyway");
        assert_eq!(
            refused(UNINSTALL),
            format!("systemctl --user disable {NAME}: no bus")
        );
        // Still enabled, so its file stays: without it there'd be no turning it off.
        assert!(Platform::Systemd.file().exists());
    });
}

#[test]
fn a_unit_written_by_hand_is_replaced_only_with_force() {
    let test = concat!(
        module_path!(),
        "::a_unit_written_by_hand_is_replaced_only_with_force"
    );
    managed(test, "0", "", |dir, tokio| {
        let socket = dir.join("d.sock");
        for platform in [Platform::Systemd, Platform::Launchd] {
            let file = platform.file();
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "by hand").unwrap();
            let refused = tokio
                .block_on(run_on(platform, &socket, INSTALL))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("by hand") && refused.contains("--force"));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "by hand");
            assert!(!start_installed_on(platform, &socket), "not ours to start");
            let force = Opts {
                force: true,
                ..INSTALL
            };
            tokio.block_on(run_on(platform, &socket, force)).unwrap();
            let now = std::fs::read_to_string(&file).unwrap();
            assert!(now.contains(MARKER), "{now}");
        }
    });
}

#[test]
fn print_shows_the_launchd_agent_and_changes_nothing() {
    let test = concat!(
        module_path!(),
        "::print_shows_the_launchd_agent_and_changes_nothing"
    );
    let ran = managed(test, "0", "", |dir, tokio| {
        // An agent of the user's, in a folder the service's PATH leaves out.
        std::fs::write(dir.join("bin/claude"), "").unwrap();
        let print = Opts {
            print: true,
            ..INSTALL
        };
        tokio
            .block_on(run_on(Platform::Launchd, &dir.join("d.sock"), print))
            .unwrap();
        assert_eq!(calls(dir), [""; 0]);
        assert!(!Platform::Launchd.file().exists());
    });
    if let Some(ran) = ran {
        assert!(ran.out.contains("<key>RunAtLoad</key>"));
        assert!(ran.out.contains("would run: launchctl bootstrap gui/"));
        assert!(
            ran.err
                .contains("warning: claude is on your PATH but not the service's"),
            "{}",
            ran.err
        );
    }
}

/// A client that finds no daemon starts the service, when that serves its socket.
#[test]
fn a_client_starts_the_installed_service_for_its_own_socket_only() {
    let test = concat!(
        module_path!(),
        "::a_client_starts_the_installed_service_for_its_own_socket_only"
    );
    managed(test, "0", "launchctl kickstart*", |dir, tokio| {
        let socket = dir.join("d.sock");
        for (platform, says) in [
            (
                Platform::Systemd,
                vec![format!("systemctl --user start --no-block {NAME}")],
            ),
            (
                // Not loaded, so it's loaded.
                Platform::Launchd,
                vec![
                    format!("launchctl kickstart {}", launchd_target()),
                    format!(
                        "launchctl bootstrap {} {}",
                        launchd_domain(),
                        Platform::Launchd.file().display()
                    ),
                ],
            ),
        ] {
            let before = told(dir).len();
            assert!(!start_installed_on(platform, &socket), "not set up yet");
            assert_eq!(told(dir).len(), before);
            tokio.block_on(run_on(platform, &socket, INSTALL)).unwrap();
            let before = told(dir).len();
            assert!(!start_installed_on(platform, &dir.join("other.sock")));
            assert_eq!(told(dir).len(), before);
            assert!(start_installed_on(platform, &socket));
            assert_eq!(told(dir)[before..], says);
        }
        // One set up for the default socket names none.
        let socket = valkyrie_proto::default_socket_path();
        tokio
            .block_on(run_on(Platform::Systemd, &socket, INSTALL))
            .unwrap();
        assert!(start_installed_on(Platform::Systemd, &socket));
    });
}

#[test]
fn a_service_that_wont_start_leaves_the_client_to_start_a_daemon() {
    let test = concat!(
        module_path!(),
        "::a_service_that_wont_start_leaves_the_client_to_start_a_daemon"
    );
    managed(test, "0", "* start --no-block *", |dir, tokio| {
        let socket = dir.join("d.sock");
        tokio
            .block_on(run_on(Platform::Systemd, &socket, INSTALL))
            .unwrap();
        assert!(!start_installed_on(Platform::Systemd, &socket));
    });
}
