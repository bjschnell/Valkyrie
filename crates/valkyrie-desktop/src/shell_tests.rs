//! What the window stands on, against a fake daemon, a stand-in `valk` and a
//! stand-in `ssh` (backlog #611).

use crate::install;
use crate::pair::Pairing;
use crate::start::{Host as _, StartError, Valk};
use crate::watch::{self, Board, Event, Source, Tray};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use valkyrie_proto::codec::{read_frame, write_frame};
use valkyrie_proto::remote::Host;
use valkyrie_proto::{
    AgentState, AgentStatus, AskKind, ClientMsg, Decision, LaunchOffer, PROTOCOL, QueueItem, Reply,
    ServerMsg,
};
use valkyrie_web::proof::Local;

/// The folder a test that runs by itself has.
const APART: &str = "VALK_TEST_APART";

/// Reruns `test` in a process of its own, whose home, state and PATH are a folder
/// made for it: these are the process's, and the other tests here have them too.
/// `None` once it passed there; the folder, in the process that runs it.
fn apart(test: &str, vars: &[(&str, &str)]) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(APART) {
        return Some(dir.into());
    }
    // Short: a socket's path has about 100 bytes, and macOS's temp folder takes 50.
    let short: String = test.split('_').filter_map(|w| w.chars().next()).collect();
    let dir = std::env::temp_dir().join(format!("vd{short}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([&format!("shell_tests::{test}"), "--exact", "--nocapture"]);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("VALK_") {
            cmd.env_remove(key);
        }
    }
    let path = if cfg!(unix) { "/usr/bin:/bin" } else { "" };
    let bins = std::iter::once(dir.join("bin")).chain(std::env::split_paths(path));
    cmd.env(APART, &dir)
        .env("PATH", std::env::join_paths(bins).unwrap())
        .env("HOME", dir.join("home"))
        .env("USERPROFILE", dir.join("home"))
        .env("LOCALAPPDATA", dir.join("local"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env_remove("CARGO_HOME");
    for (key, sub) in vars {
        cmd.env(key, dir.join(sub));
    }
    let out = cmd.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).unwrap();
    None
}

fn file(at: &Path) -> PathBuf {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, "").unwrap();
    at.to_owned()
}

/// A `sh` script on the test's PATH.
#[cfg(unix)]
fn script(at: PathBuf, text: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(&at, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
    at
}

/// A daemon that answers what the app asks, and pushes what the test says.
struct Daemon {
    socket: PathBuf,
    asked: Arc<Mutex<Vec<ClientMsg>>>,
    /// `None` hangs up on whoever is connected.
    push: broadcast::Sender<Option<ServerMsg>>,
}

impl Daemon {
    fn new(dir: &Path, protocol: u32, refuses: Option<&'static str>) -> Daemon {
        let socket = dir.join("run").join("d.sock");
        valkyrie_proto::ensure_private_dir(socket.parent().unwrap()).unwrap();
        // Windows' accept takes `&mut`.
        #[cfg_attr(unix, allow(unused_mut))]
        let mut listener = valkyrie_proto::ipc::Listener::bind(&socket).unwrap();
        let asked: Arc<Mutex<Vec<ClientMsg>>> = Arc::default();
        let (push, _) = broadcast::channel(16);
        let (seen, pushes) = (asked.clone(), push.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (mut rd, mut wr) = tokio::io::split(stream);
                let (say, mut said) = mpsc::unbounded_channel::<Option<ServerMsg>>();
                let mut pushed = pushes.subscribe();
                let seen = seen.clone();
                let reader = tokio::spawn(async move {
                    while let Ok(Some(msg)) = read_frame::<_, ClientMsg>(&mut rd).await {
                        seen.lock().unwrap().push(msg.clone());
                        let Some(req) = serde_json::to_value(&msg).unwrap()["req"].as_u64() else {
                            continue;
                        };
                        let reply = match msg {
                            ClientMsg::Hello { .. } => serde_json::from_value(
                                serde_json::json!({"t": "hello", "protocol": protocol}),
                            )
                            .unwrap(),
                            // Nothing typed since 1970: you're away.
                            ClientMsg::Presence { .. } => Reply::Presence { last_ms: 0 },
                            ClientMsg::Dump { session, .. } => Reply::Text {
                                text: format!("$ go\nsession {session} asks\n> _\n"),
                            },
                            _ => Reply::Done,
                        };
                        let vouch =
                            matches!(seen.lock().unwrap().last(), Some(ClientMsg::Vouch { .. }));
                        let answer = match refuses {
                            Some(why) if vouch => ServerMsg::Err {
                                req,
                                message: why.into(),
                            },
                            _ => ServerMsg::Ok { req, reply },
                        };
                        let _ = say.send(Some(answer));
                    }
                    let _ = say.send(None);
                });
                tokio::spawn(async move {
                    loop {
                        let next = tokio::select! {
                            said = said.recv() => said.flatten(),
                            pushed = pushed.recv() => pushed.ok().flatten(),
                        };
                        let Some(msg) = next else { break };
                        if write_frame(&mut wr, &msg).await.is_err() {
                            break;
                        }
                    }
                    reader.abort();
                });
            }
        });
        Daemon {
            socket,
            asked,
            push,
        }
    }

    fn says(&self, msg: ServerMsg) {
        self.push.send(Some(msg)).unwrap();
    }

    fn vouched(&self) -> usize {
        let asked = self.asked.lock().unwrap();
        let ours = |m: &&ClientMsg| matches!(m, ClientMsg::Vouch { what, .. } if what == valkyrie_proto::VOUCH_DESKTOP_PAIRING);
        asked.iter().filter(ours).count()
    }
}

async fn soon<T>(what: &str, wait: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .unwrap_or_else(|_| panic!("never {what}"))
}

const URL: &str = "http://127.0.0.1:8790";

// install, start.

#[test]
fn a_valk_is_found_where_each_installer_puts_it() {
    let Some(dir) = apart("a_valk_is_found_where_each_installer_puts_it", &[]) else {
        return;
    };
    let name = install::name();
    let home = install::home().unwrap();
    assert!(home.starts_with(&dir) && home.ends_with(&name), "{home:?}");
    // None anywhere: whatever the PATH turns out to have.
    assert_eq!(Valk::find().exe, Path::new(&name));
    assert_eq!((install::on_path(), install::elsewhere()), (None, None));

    let cargo = file(&dir.join("home/.cargo/bin").join(&name));
    assert_eq!(install::cargo_bin(), Some(cargo.clone()));
    assert_eq!(install::elsewhere(), Some(cargo.clone()));
    assert_eq!(Valk::find().exe, cargo);
    // One on the PATH is the user's too, but a dock doesn't have their PATH.
    let on_path = file(&dir.join("bin").join(&name));
    assert_eq!(install::on_path(), Some(on_path.clone()));
    assert_eq!(install::elsewhere(), Some(on_path));
    assert_eq!(Valk::find().exe, cargo);
    // The installers' place comes before cargo's, and what its launcher runs first.
    file(&home);
    assert_eq!(Valk::find().exe, home);
    let version = file(&home.with_file_name("versions").join("1").join("valk.exe"));
    let launcher = "\"%~dp0versions\\1\\valk.exe\" %*";
    std::fs::write(home.with_file_name("valk.cmd"), launcher).unwrap();
    assert_eq!(Valk::find().exe, version);
}

#[test]
fn cargo_home_says_where_cargos_valk_is() {
    let vars = [("CARGO_HOME", "elsewhere")];
    if let Some(dir) = apart("cargo_home_says_where_cargos_valk_is", &vars) {
        let valk = dir.join("elsewhere/bin").join(install::name());
        assert_eq!(install::cargo_bin(), Some(valk));
    }
}

#[tokio::test]
async fn a_port_is_checked_and_a_record_read() {
    let Some(dir) = apart("a_port_is_checked_and_a_record_read", &[]) else {
        return;
    };
    let valk = Valk { exe: "valk".into() };
    // Nothing listens on port 1, and no other test can be given it.
    let nothing = SocketAddr::from(([127, 0, 0, 1], 1));
    assert_eq!(valk.check(nothing).await.unwrap(), Local::Nothing);
    let stranger = web_app(0).await;
    assert_eq!(valk.check(stranger).await.unwrap(), Local::Stranger);

    assert_eq!(valk.recorded(), None);
    let record = dir.join("state/valkyrie/web/listen");
    std::fs::write(record, "127.0.0.1:9001\n").unwrap();
    assert_eq!(valk.recorded(), Some("127.0.0.1:9001".parse().unwrap()));
}

#[test]
fn what_went_wrong_names_the_address() {
    let addr = "127.0.0.1:8790".parse().unwrap();
    let stranger = StartError::Stranger(addr).to_string();
    assert!(stranger.starts_with("Something answers on 127.0.0.1:8790, and it isn't your"));
    let silent = StartError::Silent(addr).to_string();
    assert!(silent.contains("nothing answers on 127.0.0.1:8790"));
}

#[cfg(unix)]
#[tokio::test]
async fn setting_up_runs_valk_web_up_or_an_older_valks_setup() {
    let test = "setting_up_runs_valk_web_up_or_an_older_valks_setup";
    let Some(dir) = apart(test, &[]) else {
        return;
    };
    let addr = "127.0.0.1:8790".parse().unwrap();
    let log = dir.join("log");
    let valk = |then: &str| Valk {
        exe: script(
            dir.join("bin/valk"),
            &format!("echo \"$*\" >> '{}'\n{then}", log.display()),
        ),
    };
    let ran = || {
        let said = std::fs::read_to_string(&log).unwrap();
        std::fs::remove_file(&log).unwrap();
        said
    };
    valk("exit 0").setup(addr).await.unwrap();
    assert_eq!(ran(), "web up\n");
    // One from before `web up`: clap's usage error, then the old way.
    valk("[ \"$1\" = setup ] || exit 2")
        .setup(addr)
        .await
        .unwrap();
    assert_eq!(ran(), "web up\nsetup web --local --listen 127.0.0.1:8790\n");
    let failed = valk("echo 'Error: no systemd here' >&2; exit 1");
    let why = failed.setup(addr).await.unwrap_err().to_string();
    assert_eq!(why, "no systemd here");
    let gone = Valk {
        exe: dir.join("none"),
    };
    let why = gone.setup(addr).await.unwrap_err().to_string();
    assert!(why.starts_with("run ") && why.ends_with("none"), "{why}");
}

/// An HTTP server that isn't a `valk web`, on `port` (0: any). Runs until the test ends.
async fn web_app(port: u16) -> SocketAddr {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.read(&mut [0; 1024]).await;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
        }
    });
    addr
}

// pair.

#[tokio::test]
async fn a_launch_gets_one_link_and_only_once_the_daemon_vouched() {
    let test = "a_launch_gets_one_link_and_only_once_the_daemon_vouched";
    let Some(dir) = apart(test, &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL, None);
    let pairing = Pairing::new();
    let link = pairing.link(&daemon.socket, URL).await.unwrap().unwrap();
    assert!(link.starts_with(&format!("{URL}/#pair=")), "{link}");
    assert_eq!(pairing.link(&daemon.socket, URL).await.unwrap(), None);
    assert_eq!(daemon.vouched(), 1);
}

#[tokio::test]
async fn a_refusal_is_the_launchs_answer_too() {
    let Some(dir) = apart("a_refusal_is_the_launchs_answer_too", &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL, Some("an agent started this"));
    let pairing = Pairing::new();
    let why = pairing.link(&daemon.socket, URL).await.unwrap_err();
    assert!(why.to_string().contains("an agent started this"), "{why}");
    assert_eq!(pairing.link(&daemon.socket, URL).await.unwrap(), None);
    // No code was made for it.
    assert!(!dir.join("state").exists());
}

#[tokio::test]
async fn a_daemon_of_another_version_is_asked_for_nothing() {
    let Some(dir) = apart("a_daemon_of_another_version_is_asked_for_nothing", &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL + 1, None);
    let pairing = Pairing::new();
    // The try is still there once `valk upgrade` has run.
    for _ in 0..2 {
        let why = pairing.link(&daemon.socket, URL).await.unwrap_err();
        assert!(why.to_string().contains("run `valk upgrade`"), "{why}");
    }
    assert_eq!(daemon.vouched(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn another_machines_link_is_made_there_once_this_daemon_vouched() {
    let test = "another_machines_link_is_made_there_once_this_daemon_vouched";
    let Some(dir) = apart(test, &[]) else {
        return;
    };
    let log = dir.join("log");
    let said = "echo 'Welcome to box'; echo 'http://127.0.0.1:8790/#pair=c0de'";
    script(
        dir.join("bin/ssh"),
        &format!("echo \"$*\" >> '{}'\n{said}", log.display()),
    );
    let host = Host::parse("me@box").unwrap();
    let there = "127.0.0.1:8790".parse().unwrap();
    let url = "http://127.0.0.1:9100";

    let refusing = Daemon::new(&dir.join("no"), PROTOCOL, Some("not for an agent"));
    let pairing = Pairing::new();
    let asked = pairing
        .remote_link(&refusing.socket, &host, url, there, || true)
        .await;
    assert!(asked.unwrap_err().to_string().contains("not for an agent"));
    assert!(!log.exists(), "the other machine wasn't asked");

    let daemon = Daemon::new(&dir, PROTOCOL, None);
    let pairing = Pairing::new();
    let ask = || pairing.remote_link(&daemon.socket, &host, url, there, || true);
    let link = ask().await.unwrap();
    assert_eq!(link.as_deref(), Some("http://127.0.0.1:9100/#pair=c0de"));
    assert_eq!(ask().await.unwrap(), None);
    let ssh = std::fs::read_to_string(&log).unwrap();
    assert_eq!(ssh.lines().count(), 1, "{ssh}");
    assert!(
        ssh.contains("BatchMode=yes") && ssh.contains(" me@box "),
        "{ssh}"
    );
    assert!(
        ssh.trim_end()
            .ends_with("web --listen 127.0.0.1:8790 open --print")
    );
}

/// Whatever has the port once the tunnel's gone would get the code (backlog #652).
#[cfg(unix)]
#[tokio::test]
async fn no_code_goes_to_a_host_whose_tunnel_closed() {
    let Some(dir) = apart("no_code_goes_to_a_host_whose_tunnel_closed", &[]) else {
        return;
    };
    let log = dir.join("log");
    script(
        dir.join("bin/ssh"),
        &format!(
            "echo \"$*\" >> '{}'; echo 'http://127.0.0.1:8790/#pair=c0de'",
            log.display()
        ),
    );
    let host = Host::parse("box").unwrap();
    let there = "127.0.0.1:8790".parse().unwrap();
    let url = "http://127.0.0.1:9100";
    let daemon = Daemon::new(&dir, PROTOCOL, None);
    let closed = "the tunnel to box closed; connect to it again";

    // Before Pair: nobody is asked, and the launch's one try is still there.
    let pairing = Pairing::new();
    let link = pairing.remote_link(&daemon.socket, &host, url, there, || false);
    assert_eq!(link.await.unwrap_err().to_string(), closed);
    assert_eq!(daemon.vouched(), 0);
    assert!(!log.exists(), "the other machine was asked");
    // While the other machine makes the code: it isn't used.
    let until_asked = || !log.exists();
    let link = pairing.remote_link(&daemon.socket, &host, url, there, until_asked);
    assert_eq!(link.await.unwrap_err().to_string(), closed);
    assert_eq!(daemon.vouched(), 1);
}

// hosts.

/// The hosts file with `box` on `port`, and an `ssh` to it: `tunnel` is what the one
/// that forwards does; the rest is a web app that runs there on port 9999.
#[cfg(unix)]
fn a_box(dir: &Path, port: u16, tunnel: &str) -> Host {
    let hosts = valkyrie_proto::remote::hosts_file();
    file(&hosts);
    let known =
        format!("{{\"next_port\":{port},\"hosts\":[{{\"host\":\"box\",\"port\":{port}}}]}}");
    std::fs::write(hosts, known).unwrap();
    script(
        dir.join("bin/ssh"),
        &format!(
            "echo \"$*\" >> '{0}/log'\ncase \"$*\" in\n\
             *' -N -L '*) cd '{0}'; {tunnel};;\n\
             *'web address') echo 127.0.0.1:9999;;\nesac",
            dir.display()
        ),
    );
    Host::parse("box").unwrap()
}

/// A port nobody listens on: bound, then let go.
#[cfg(unix)]
fn free_port() -> u16 {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    free.local_addr().unwrap().port()
}

#[cfg(unix)]
#[tokio::test]
async fn a_tunnel_forwards_the_hosts_own_port_and_says_when_it_died() {
    let test = "a_tunnel_forwards_the_hosts_own_port_and_says_when_it_died";
    let Some(dir) = apart(test, &[]) else {
        return;
    };
    let port = free_port();
    let holds = "echo valk-forwarded; echo 'channel 2: open failed' >&2
        until [ -e gone ]; do sleep 0.05; done";
    let host = a_box(&dir, port, holds);
    // The port must be free until `ssh` has it: only then does the web app answer.
    let log = dir.join("log");
    let ssh = move || std::fs::read_to_string(&log).unwrap_or_default();
    let asked = ssh.clone();
    tokio::spawn(async move {
        while !asked().contains(" -N -L ") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        web_app(port).await;
    });
    let open = crate::hosts::Tunnel::open(&host);
    let mut tunnel = soon("opened", open).await.unwrap();
    assert_eq!((tunnel.host.as_str(), tunnel.port), ("box", port));
    assert_eq!(tunnel.there, "127.0.0.1:9999".parse().unwrap());
    assert!(tunnel.alive());
    let ssh = ssh();
    let forward = format!(" -N -L 127.0.0.1:{port}:127.0.0.1:9999 box");
    assert!(ssh.trim_end().ends_with(&forward), "{ssh}");
    let calls = ssh.lines().filter(|l| l.contains("BatchMode=yes"));
    assert_eq!(calls.count(), 3, "never asks for a password: {ssh}");
    file(&dir.join("gone"));
    let died = async {
        while tunnel.alive() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    soon("died", died).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_tunnel_that_cant_open_says_what_ssh_said() {
    let Some(dir) = apart("a_tunnel_that_cant_open_says_what_ssh_said", &[]) else {
        return;
    };
    let host = a_box(
        &dir,
        free_port(),
        "echo 'bind: Address already in use' >&2; exit 255",
    );
    let open = async |host| match crate::hosts::Tunnel::open(host).await {
        Ok(_) => panic!("it opened"),
        Err(e) => format!("{e:#}"),
    };
    let why = open(&host).await;
    assert!(why.starts_with("the tunnel to box closed ("), "{why}");
    assert!(why.ends_with("bind: Address already in use"), "{why}");
    script(dir.join("bin/ssh"), "exit 255");
    let why = open(&host).await;
    assert!(why.contains("the web app isn't running on box"), "{why}");
}

// watch.

fn asks(session: u32, seq: u64) -> QueueItem {
    QueueItem {
        holds: 0,
        session,
        name: format!("proj{session}"),
        auto_name: false,
        cwd: "/".into(),
        status: AgentStatus {
            agent: "claude".into(),
            state: AgentState::NeedsInput,
            ask: Some(AskKind::Bell),
            seq,
            seen: false,
            ..AgentStatus::default()
        },
        flag: None,
        report: None,
        wrap: None,
        work: None,
    }
}

fn queue(items: Vec<QueueItem>) -> ServerMsg {
    ServerMsg::Queue {
        items,
        moves: Vec::new(),
        replies: Vec::new(),
    }
}

fn notice(text: &str) -> ServerMsg {
    ServerMsg::Notice {
        text: text.into(),
        sound: None,
        disk: false,
    }
}

/// Follows `source`; what it says, and the task, which ends once nobody listens.
fn follow(
    source: Source,
) -> (
    mpsc::UnboundedReceiver<watch::Report>,
    tokio::task::JoinHandle<()>,
) {
    let (events, seen) = mpsc::unbounded_channel();
    (seen, tokio::spawn(watch::run(source, || false, events)))
}

#[tokio::test]
async fn the_daemon_is_followed_and_found_again_after_an_upgrade() {
    let test = "the_daemon_is_followed_and_found_again_after_an_upgrade";
    let Some(dir) = apart(test, &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL, None);
    let (mut seen, task) = follow(Source::Local(daemon.socket.clone()));
    let mut next = async || soon("said", seen.recv()).await.unwrap();
    assert_eq!(next().await, (None, Event::Online(true)));
    daemon.says(queue(vec![asks(1, 1)]));
    assert_eq!(next().await, (None, Event::Count(1)));
    daemon.says(notice("the build is done"));
    let (None, Event::Notify(note)) = next().await else {
        panic!("no notification")
    };
    assert_eq!(
        (note.body.as_str(), note.session),
        ("the build is done", None)
    );

    daemon.push.send(None).unwrap();
    assert_eq!(next().await, (None, Event::Online(false)));
    assert_eq!(next().await, (None, Event::Online(true)));
    // The count was forgotten with the connection: the same one is news.
    daemon.says(queue(vec![asks(1, 1)]));
    assert_eq!(next().await, (None, Event::Count(1)));

    let builds = |m: &ClientMsg| {
        matches!(
            m,
            ClientMsg::Hello {
                client: Some(_),
                ..
            }
        )
    };
    let shows = |m: &ClientMsg| matches!(m, ClientMsg::WatchNotices { shows: true, .. });
    let asked = daemon.asked.lock().unwrap().clone();
    assert_eq!(asked.iter().filter(|m| builds(m)).count(), 2);
    assert_eq!(asked.iter().filter(|m| shows(m)).count(), 2);
    drop(seen);
    daemon.says(notice("nobody hears this"));
    soon("stopped", task).await.unwrap();
}

#[tokio::test]
async fn a_daemon_past_this_app_is_said_once() {
    let Some(dir) = apart("a_daemon_past_this_app_is_said_once", &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL + 1, None);
    let (mut seen, task) = follow(Source::Local(daemon.socket.clone()));
    assert_eq!(
        soon("said", seen.recv()).await,
        Some((None, Event::Outdated))
    );
    let next = soon("said", seen.recv()).await;
    assert_eq!(next, Some((None, Event::Online(false))));
    // Tried again, and nothing more to say about it.
    let again = async {
        while daemon.asked.lock().unwrap().len() < 3 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    soon("tried again", again).await;
    assert!(seen.try_recv().is_err());
    assert!(!watch::Outdated.to_string().is_empty());
    drop(seen);
    soon("stopped", task).await.unwrap();
}

#[tokio::test]
async fn a_bell_you_missed_says_what_is_on_its_screen() {
    let Some(dir) = apart("a_bell_you_missed_says_what_is_on_its_screen", &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL, None);
    // It has waited past the twenty seconds an item gets before it notifies.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let mut tray = Tray::default();
    tray.on(&queue(vec![]), false, now - 60_000);
    tray.on(&queue(vec![asks(4, 1)]), false, now - 60_000);
    assert!(tray.waiting());
    let (events, mut seen) = mpsc::unbounded_channel();
    let source = Source::Local(daemon.socket.clone());
    let mut online = None;
    let following = watch::follow(&source, &mut tray, &|| false, &events, &mut online);
    let heard = async {
        assert_eq!(seen.recv().await, Some((None, Event::Online(true))));
        let Some((None, Event::Notify(note))) = seen.recv().await else {
            panic!("no notification")
        };
        note
    };
    let note = tokio::select! {
        note = soon("notified", heard) => note,
        ended = following => panic!("{ended:?}"),
    };
    assert_eq!(note.session, Some(4));
    assert_eq!(note.title, "proj4 · Claude needs you");
    assert_eq!(note.body, "session 4 asks");
}

/// The far end of the stand-in `ssh`: joins its pipes to the daemon's socket. No test
/// of its own; it does nothing unless that script runs it.
#[cfg(unix)]
#[test]
fn bridge_end() {
    use std::io::{Read, Write};
    // Not `io::copy`: on Linux it splices, which holds the pipe's lock while the
    // other side has nothing to say, and the app's read of that pipe waits on it.
    fn join(mut from: impl Read, mut to: impl Write) {
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            if to.write_all(&buf[..n]).is_err() {
                break;
            }
        }
    }
    let (Some(to), Ok(down)) = (
        std::env::var_os("BRIDGE_TO"),
        std::fs::File::options().write(true).open("/dev/fd/3"),
    ) else {
        return;
    };
    let socket = std::os::unix::net::UnixStream::connect(to).unwrap();
    let up = socket.try_clone().unwrap();
    std::thread::spawn(move || join(std::io::stdin(), up));
    join(socket, down);
    std::process::exit(0);
}

#[cfg(unix)]
#[tokio::test]
async fn another_machines_daemon_is_followed_through_ssh() {
    let Some(dir) = apart("another_machines_daemon_is_followed_through_ssh", &[]) else {
        return;
    };
    let daemon = Daemon::new(&dir, PROTOCOL, None);
    let exe = std::env::current_exe().unwrap();
    script(
        dir.join("bin/ssh"),
        &format!(
            "echo \"$*\" >> '{}/log'\necho 'Welcome to box' >&2\n\
             export BRIDGE_TO='{}'\nexec 3>&1\n\
             exec '{}' shell_tests::bridge_end --exact --nocapture >/dev/null",
            dir.display(),
            daemon.socket.display(),
            exe.display()
        ),
    );
    let host = Host::parse("box").unwrap();
    let (mut seen, task) = follow(Source::Remote(host.clone()));
    let mut next = async || soon("said", seen.recv()).await.unwrap();
    assert_eq!(next().await, (Some(host.clone()), Event::Online(true)));
    daemon.says(queue(vec![asks(1, 1), asks(2, 1)]));
    assert_eq!(next().await, (Some(host.clone()), Event::Count(2)));
    let ssh = std::fs::read_to_string(dir.join("log")).unwrap();
    assert!(ssh.contains("BatchMode=yes"), "{ssh}");
    assert!(ssh.trim_end().ends_with(" bridge"), "{ssh}");
    daemon.push.send(None).unwrap();
    assert_eq!(next().await, (Some(host), Event::Online(false)));
    task.abort();
}

#[test]
fn a_decision_waits_for_you_to_be_away_and_an_offer_is_no_news() {
    let decision: Decision = serde_json::from_value(serde_json::json!({
        "id": 12, "project": "/r/app", "title": "use pnpm", "body": "", "kind": "decision",
        "status": "proposed", "created": 0, "updated": 3
    }))
    .unwrap();
    let ready: LaunchOffer = serde_json::from_value(serde_json::json!({
        "id": 5, "project": "/r/app", "item": 45, "number": 7, "title": "fix it",
        "why": "its blockers shipped", "agent": "claude", "made": 0
    }))
    .unwrap();
    let mut tray = Tray::default();
    let proposals = |items| ServerMsg::Proposals { items };
    let offers = |launches| ServerMsg::Items {
        items: Vec::new(),
        launches,
    };
    // What waited before the app started isn't news.
    assert_eq!(tray.on(&proposals(vec![]), false, 0), []);
    assert_eq!(tray.on(&offers(vec![]), false, 0), []);
    assert!(!tray.waiting());
    assert_eq!(tray.on(&proposals(vec![decision]), false, 0), []);
    assert_eq!(tray.on(&offers(vec![ready]), false, 0), []);
    let now = 600_000;
    assert!(tray.due(now, now - 1_000, false).is_empty(), "you're here");
    let notes = tray.due(now, 0, false);
    let titles: Vec<&str> = notes.iter().map(|n| n.title.as_str()).collect();
    // What the supervisor offers to start is never one (#794).
    assert_eq!(titles, ["A decision to review"]);
}

#[test]
fn a_notification_leaves_the_trays_label_alone() {
    let host = Host::parse("box").unwrap();
    let mut board = Board::default();
    let [Event::Notify(note)] = &Tray::default().on(&notice("hi"), true, 0)[..] else {
        panic!("no notification")
    };
    let note = Event::Notify(note.clone());
    assert_eq!(board.on(None, &note, "V"), None);
    assert_eq!(board.on(Some(&host), &note, "V"), None);
    assert_eq!(board.on(None, &Event::Gone, "V"), None);
}
