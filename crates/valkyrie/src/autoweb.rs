//! The web app started with the daemon (backlog #316): the daemon serving this
//! machine keeps a `valk web` running, bound to localhost unless `web_listen`
//! names another address, while the `web_server` setting is on (the default).
//! `valk web server off`, the TUI's settings panel or the web app's Settings
//! turn it off. The server stops by
//! itself once the setting goes off (`valkyrie_web::Options::managed`); this side
//! only starts one when nothing answers on the address.
//!
//! It stands aside for a `valk setup web` service (phones over the tailnet, the
//! desktop app), which owns the server then, and for anything else on the port.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use valkyrie_daemon::web::{self, Report};
use valkyrie_proto::NoWindow as _;
use valkyrie_proto::WebRun;

/// The setting, and the environment variable that overrides it for one run.
pub const KEY: &str = "web_server";
pub const ENV: &str = "VALK_WEB_SERVER";

/// Where it listens unless `web_listen` in `settings.toml` names another address:
/// the same one `valk web` and `valk setup web` default to.
pub const LISTEN: SocketAddr = valkyrie_proto::WEB_LISTEN;

/// How often the daemon looks whether one should be started.
const EVERY: Duration = Duration::from_secs(3);

pub fn on() -> bool {
    valkyrie_proto::setting_on(ENV, KEY)
}

/// Where the server listens and the address phones open, from `settings.toml`.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// `web_listen`: localhost by default; a tailnet IP or `0.0.0.0` puts it
    /// beyond this machine, which `valk web` warns about in its log.
    pub listen: SocketAddr,
    /// `web_url`: the name phones open (a proxy, a tunnel, a MagicDNS alias).
    /// None leaves it to `valk web`: the tailnet name, else the listen address.
    pub url: Option<String>,
}

impl Place {
    pub fn now() -> Place {
        Place::from(
            valkyrie_proto::setting(web::LISTEN).as_deref(),
            valkyrie_proto::setting(web::URL).as_deref(),
        )
    }

    fn from(listen: Option<&str>, url: Option<&str>) -> Place {
        let listen = match listen.map(str::trim).filter(|v| !v.is_empty()) {
            None => LISTEN,
            Some(v) => valkyrie_proto::parse_web_listen(v).unwrap_or_else(|| {
                tracing::warn!(
                    "web_listen = {v:?} isn't an address like 127.0.0.1:8790; using {LISTEN}"
                );
                LISTEN
            }),
        };
        let url = url
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        Place { listen, url }
    }

    /// `valk web`'s arguments after `web`.
    fn args(&self) -> Vec<String> {
        let mut args = vec![
            "--managed".into(),
            "--listen".into(),
            self.listen.to_string(),
        ];
        if let Some(url) = &self.url {
            args.extend(["--url".into(), url.clone()]);
        }
        args
    }
}

/// Whether the daemon on `socket` should keep a web server: only the one serving
/// this machine (not `--dev`, not a test's or a verify run's on a socket of its
/// own). While a `valk setup web` service is set up, `keep` stands aside for it.
pub fn applies(socket: &Path, dev: bool) -> bool {
    !dev && socket == valkyrie_proto::default_socket_path()
}

/// How long the default phone URL (the tailnet name) is trusted before
/// `tailscale status` is asked again.
const DEFAULT_URL_EVERY: Duration = Duration::from_secs(60);

/// Runs for as long as the daemon does: starts `exe web` whenever the setting is
/// on and nothing listens on the address, restarts it when `web_listen` or
/// `web_url` changes, and reaps it when it stops. Says what it's doing to the
/// daemon's web server page (`valkyrie_daemon::web`) each time it looks.
pub async fn keep(exe: PathBuf, socket: PathBuf) {
    // After an upgrade handoff, the server the old image started (backlog #318).
    let mut child: Option<(Kid, Place)> = Kid::adopt();
    let mut default_url: Option<(SocketAddr, String, Instant)> = None;
    loop {
        // First, so the daemon is listening before its server connects to it.
        tokio::time::sleep(EVERY).await;
        let place = Place::now();
        if let Some((c, started)) = &mut child {
            if c.exited() {
                Kid::forget();
                child = None;
            } else if *started != place {
                tracing::info!("web_listen or web_url changed; restarting valk web");
                c.kill().await;
                Kid::forget();
                child = None;
            }
        }
        let run = if child.is_some() {
            WebRun::Running
        } else if crate::service::installed() {
            WebRun::Service
        } else if !on() {
            WebRun::Off
        } else if std::net::TcpListener::bind(place.listen).is_err() {
            // Something else has it: a `valk web` in a terminal, another program.
            WebRun::Taken
        } else {
            match start(&exe, &socket, &place) {
                Ok(c) => {
                    tracing::info!("started valk web on {}", place.listen);
                    Kid::record(&c, &place);
                    child = Some((Kid::Spawned(c), place.clone()));
                    WebRun::Running
                }
                Err(e) => {
                    tracing::warn!("couldn't start valk web: {e:#}");
                    WebRun::Taken
                }
            }
        };
        let fresh = default_url
            .as_ref()
            .is_some_and(|(at, _, when)| *at == place.listen && when.elapsed() < DEFAULT_URL_EVERY);
        if !fresh {
            let listen = place.listen;
            if let Ok(url) =
                tokio::task::spawn_blocking(move || valkyrie_web::public_url(None, listen)).await
            {
                default_url = Some((listen, url, Instant::now()));
            }
        }
        web::report(Report {
            run,
            listen: place.listen,
            url: place.url.clone(),
            default_url: default_url.as_ref().map(|(_, url, _)| url.clone()),
        });
    }
}

/// The server this daemon started: the handle from spawning it, or, after an
/// upgrade handoff (where only the pid crossed the exec), its pid.
enum Kid {
    Spawned(tokio::process::Child),
    #[cfg(unix)]
    Adopted(libc::pid_t),
}

/// `<state dir>/web/managed`: the daemon's pid, then the server's, its listen
/// address and its URL, one per line. Written when it's started, removed when
/// it's reaped, so a pid in it is never one the system has handed out again.
fn record_file() -> PathBuf {
    valkyrie_proto::state_dir().join("web/managed")
}

impl Kid {
    fn record(child: &tokio::process::Child, place: &Place) {
        let Some(pid) = child.id() else { return };
        let text = format!(
            "{}\n{pid}\n{}\n{}\n",
            std::process::id(),
            place.listen,
            place.url.as_deref().unwrap_or("")
        );
        if let Err(e) = std::fs::write(record_file(), text) {
            tracing::warn!("couldn't record the web server's pid: {e}");
        }
    }

    fn forget() {
        let _ = std::fs::remove_file(record_file());
    }

    /// The server an earlier image of this same daemon process started, if one
    /// is on record and still its child.
    fn adopt() -> Option<(Kid, Place)> {
        let text = std::fs::read_to_string(record_file()).ok()?;
        let (kid, place) = Kid::parse(&text, std::process::id())?;
        #[cfg(unix)]
        if let Kid::Adopted(pid) = kid {
            // Unreaped, it's still ours: alive, or a zombie for `exited` to reap.
            let mut status = 0;
            let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            // Gone (reaped here just now) or not ours after all.
            if rc != 0 {
                Kid::forget();
                return None;
            }
            tracing::info!("kept valk web (pid {pid}) across the upgrade");
        }
        Some((kid, place))
    }

    /// A record's server, when this daemon (`me`) wrote it. One from another
    /// daemon process (a restart, not a handoff) names nobody of ours.
    fn parse(text: &str, me: u32) -> Option<(Kid, Place)> {
        let mut lines = text.lines();
        if lines.next()?.trim().parse::<u32>().ok()? != me {
            return None;
        }
        let _pid: i64 = lines.next()?.trim().parse().ok()?;
        let place = Place::from(lines.next(), lines.next());
        #[cfg(unix)]
        return Some((Kid::Adopted(_pid as libc::pid_t), place));
        #[cfg(not(unix))]
        {
            // No handoff on Windows: nothing to adopt.
            let _ = place;
            None
        }
    }

    /// Whether it has stopped; reaps it if so.
    fn exited(&mut self) -> bool {
        match self {
            Kid::Spawned(c) => !matches!(c.try_wait(), Ok(None)),
            #[cfg(unix)]
            Kid::Adopted(pid) => {
                let mut status = 0;
                let rc = unsafe { libc::waitpid(*pid, &mut status, libc::WNOHANG) };
                rc != 0
            }
        }
    }

    async fn kill(&mut self) {
        match self {
            Kid::Spawned(c) => {
                let _ = c.kill().await;
            }
            #[cfg(unix)]
            Kid::Adopted(pid) => {
                let pid = *pid;
                unsafe { libc::kill(pid, libc::SIGKILL) };
                let _ = tokio::task::spawn_blocking(move || {
                    let mut status = 0;
                    unsafe { libc::waitpid(pid, &mut status, 0) }
                })
                .await;
            }
        }
    }
}

fn start(exe: &Path, socket: &Path, place: &Place) -> anyhow::Result<tokio::process::Child> {
    // The web app's own directory, private as its store requires.
    let dir = valkyrie_proto::state_dir().join("web");
    valkyrie_proto::ensure_private_dir(&dir)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("server.log"))?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--socket")
        .arg(socket)
        .arg("web")
        .args(place.args())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        // Nothing the daemon's sessions set for themselves.
        .env_remove("VALK_SESSION")
        .no_window();
    Ok(cmd.spawn()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_daemon_process_adopts_the_server_it_recorded() {
        let text = "4242\n977\n127.0.0.1:9000\nhttps://valk.example.com\n";
        // Another daemon process (a restart, not a handoff): not ours.
        assert!(Kid::parse(text, 4343).is_none());
        let adopted = Kid::parse(text, 4242);
        #[cfg(unix)]
        {
            let (kid, place) = adopted.expect("ours");
            assert!(matches!(kid, Kid::Adopted(977)));
            assert_eq!(
                place,
                Place::from(Some("127.0.0.1:9000"), Some("https://valk.example.com"))
            );
        }
        #[cfg(not(unix))]
        assert!(adopted.is_none(), "no handoff on Windows");
        assert!(Kid::parse("garbage", 4242).is_none());
    }

    #[test]
    fn it_listens_on_localhost_unless_told_otherwise() {
        let place = |l, u| Place::from(l, u);
        assert_eq!(place(None, None).listen, LISTEN);
        assert_eq!(place(Some(""), None).listen, LISTEN);
        assert_eq!(place(Some("nonsense"), None).listen, LISTEN);
        assert_eq!(
            place(Some("127.0.0.1:9000"), None).listen,
            "127.0.0.1:9000".parse().unwrap()
        );
        assert_eq!(
            place(Some("[::1]:9000"), None).listen,
            "[::1]:9000".parse().unwrap()
        );
        // A tailnet IP or every interface, as `valk web --listen` takes them.
        assert_eq!(
            place(Some("100.101.102.103:8790"), None).listen,
            "100.101.102.103:8790".parse().unwrap()
        );
        assert_eq!(
            place(Some("0.0.0.0:8790"), None).listen,
            "0.0.0.0:8790".parse().unwrap()
        );
    }

    #[test]
    fn web_url_names_the_address_phones_open() {
        let default = Place::from(None, None);
        assert_eq!(default.url, None);
        assert_eq!(default.args(), ["--managed", "--listen", "127.0.0.1:8790"]);
        let tailnet = Place::from(
            Some("100.101.102.103:9000"),
            Some(" https://thor.tail1.ts.net "),
        );
        assert_eq!(
            tailnet.args(),
            [
                "--managed",
                "--listen",
                "100.101.102.103:9000",
                "--url",
                "https://thor.tail1.ts.net"
            ]
        );
        assert_eq!(Place::from(None, Some("")).url, None);
    }
}
