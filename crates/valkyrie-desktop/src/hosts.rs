//! Other machines' web apps in windows of their own (backlog #179).
//!
//! Each host's web app runs there (its daemon's, asked for with `valk web up`
//! over SSH) and is forwarded to a local port of its own (`remote::tunnel`), so its
//! window has an origin of its own, and with it a device token of its own. The
//! page asks for a host by navigating to `valk-desktop://host/NAME`, as it asks
//! to pair: the window hears it, and the page can't say anything else.

use anyhow::{Context, Result, bail};
use std::net::SocketAddr;
use std::process::Stdio;
use valkyrie_proto::remote::{self, Auth, Host, Known};

/// What a page said by navigating to `valk-desktop://…`.
#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    /// `valk-desktop://pair`: the page isn't paired.
    Pair,
    /// `valk-desktop://host/NAME`: show that host's window, connecting to it
    /// first if need be; `valk-desktop://local` is this computer's.
    Host(Option<Host>),
}

/// The signal in a `valk-desktop:` address, if it is one this app knows.
pub fn signal(url: &str) -> Option<Signal> {
    let rest = url.strip_prefix("valk-desktop://")?;
    let rest = rest.trim_end_matches('/');
    match rest {
        "pair" => Some(Signal::Pair),
        "local" => Some(Signal::Host(None)),
        _ => {
            let name = percent_decode(rest.strip_prefix("host/")?)?;
            Host::parse(&name).ok().map(|h| Signal::Host(Some(h)))
        }
    }
}

/// `%XX` escapes, as `encodeURIComponent` writes them; `None` for a broken one.
fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// What a window's page is told about hosts, before its own scripts run:
/// `window.__VALK_HOSTS__`, read by the web app's host switcher.
pub fn page_script(current: Option<&Host>, known: &[Known]) -> String {
    let hosts: Vec<&str> = known.iter().map(|k| k.host.as_str()).collect();
    // Host names need no escaping (`Host::parse`), but JSON is what's safe to
    // put in a script whatever they hold.
    let json = format!(
        "{{\"current\":{},\"hosts\":[{}]}}",
        current.map_or("null".into(), |h| format!("\"{h}\"")),
        hosts
            .iter()
            .map(|h| format!("\"{h}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    format!("window.__VALK_HOSTS__ = {json}; window.dispatchEvent(new Event(\"valk-hosts\"));")
}

/// A host's web app, forwarded to `port` here while this lives.
pub struct Tunnel {
    pub host: Host,
    pub port: u16,
    /// Where the host's `valk web` listens, there.
    pub there: SocketAddr,
    /// Ends with the tunnel: killed when dropped.
    ssh: tokio::process::Child,
}

impl Tunnel {
    /// Starts the host's `valk web` if it isn't running, and forwards its port
    /// here. Never asks for a password: there's no terminal to ask on, so a key,
    /// the SSH agent, or a connection `ssh` already shares must do.
    pub async fn open(host: &Host) -> Result<Tunnel> {
        let known = remote::add_host(&remote::hosts_file(), host)?;
        let there = remote::start_web(host, Auth::Never).await?;
        remote::port_free(host, known.port).await?;
        let tunnel = remote::tunnel(host, Auth::Never, known.port, there);
        let mut ssh = tokio::process::Command::from(tunnel)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("couldn't run ssh")?;
        let forwarded = ssh.stdout.take();
        let ended = tokio::select! {
            answered = remote::web_answers(known.port, forwarded) => {
                answered.with_context(|| {
                    format!("{host}'s web app didn't answer through the tunnel")
                })?;
                ssh.try_wait()?
            }
            status = ssh.wait() => Some(status?),
        };
        if let Some(status) = ended {
            let mut said = String::new();
            if let Some(mut err) = ssh.stderr.take() {
                use tokio::io::AsyncReadExt;
                let _ = err.read_to_string(&mut said).await;
            }
            bail!("the tunnel to {host} closed ({status}): {}", said.trim());
        }
        // From now on `ssh` complains each time a forwarded connection finds
        // nothing there (the host's `valk web` restarting): left in the pipe,
        // that fills it, and `ssh` stops forwarding while it still looks alive.
        if let Some(err) = ssh.stderr.take() {
            let host = host.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut lines = tokio::io::BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(%host, "ssh: {line}");
                }
            });
        }
        Ok(Tunnel {
            host: host.clone(),
            port: known.port,
            there,
            ssh,
        })
    }

    /// Whether `ssh` still holds the tunnel.
    pub fn alive(&mut self) -> bool {
        matches!(self.ssh.try_wait(), Ok(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_page_can_say() {
        assert_eq!(signal("valk-desktop://pair"), Some(Signal::Pair));
        assert_eq!(signal("valk-desktop://local"), Some(Signal::Host(None)));
        assert_eq!(
            signal("valk-desktop://host/me%40box.ts.net"),
            Some(Signal::Host(Some(Host::parse("me@box.ts.net").unwrap())))
        );
        assert_eq!(
            signal("valk-desktop://host/box/"),
            Some(Signal::Host(Some(Host::parse("box").unwrap())))
        );
        // Nothing that could reach ssh as an option or a second word.
        assert_eq!(signal("valk-desktop://host/-oProxyCommand%3Dsh"), None);
        assert_eq!(signal("valk-desktop://host/box%20x"), None);
        assert_eq!(signal("valk-desktop://host/"), None);
        assert_eq!(signal("valk-desktop://host/%zz"), None);
        assert_eq!(signal("valk-desktop://quit"), None);
        assert_eq!(signal("http://127.0.0.1:8790/"), None);
    }

    #[test]
    fn the_page_learns_the_hosts_and_which_one_it_is() {
        let known = vec![
            Known {
                host: Host::parse("a").unwrap(),
                port: 8791,
            },
            Known {
                host: Host::parse("me@b").unwrap(),
                port: 8792,
            },
        ];
        assert_eq!(
            page_script(None, &known),
            "window.__VALK_HOSTS__ = {\"current\":null,\"hosts\":[\"a\",\"me@b\"]}; \
             window.dispatchEvent(new Event(\"valk-hosts\"));"
        );
        assert!(
            page_script(Some(&known[1].host), &[]).contains("{\"current\":\"me@b\",\"hosts\":[]}")
        );
    }
}

/// `Tunnel::open` over a stand-in for `ssh`.
#[cfg(all(test, unix))]
mod tunnel_tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    const APART: &str = "VALK_TEST_TUNNEL";

    /// Runs `body` in a process of its own, with its own folders and `ssh`: a
    /// script that does `forward` when asked for the tunnel, having written
    /// `$HOME/forwarding`.
    fn apart(name: &str, forward: &str, body: impl AsyncFnOnce(&Path, Host)) {
        if let Some(dir) = std::env::var_os(APART) {
            return tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(body(Path::new(&dir), Host::parse("box").unwrap()));
        }
        let dir = std::env::temp_dir().join(format!("valk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let ssh = dir.join("bin/ssh");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n\
             *' -N '*) : > \"$HOME/forwarding\"; {forward};;\n\
             *' web address') echo 127.0.0.1:8799;;\n\
             esac\n"
        );
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([&format!("hosts::tunnel_tests::{name}"), "--exact"])
            .env(APART, &dir)
            .env("HOME", &dir)
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("PATH", dir.join("bin"));
        let out = cmd.output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && said.contains("1 passed"),
            "{said}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn serve(listener: TcpListener) {
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 256]);
                let _ = stream.write_all(b"HTTP/1.0 200 OK\r\n\r\n");
            }
        });
    }

    /// Something that answers on `host`'s port once `ssh` has started.
    fn answers_later(dir: &Path, host: &Host) -> u16 {
        let port = remote::add_host(&remote::hosts_file(), host).unwrap().port;
        // One nobody has: the first a host gets may be the user's own.
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let free = free.local_addr().unwrap().port();
        give(port, free);
        let forwarding = dir.join("forwarding");
        std::thread::spawn(move || {
            while !forwarding.exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            serve(TcpListener::bind(("127.0.0.1", free)).unwrap());
        });
        free
    }

    /// The hosts file with `port` in place of `was`.
    fn give(was: u16, port: u16) {
        let file = remote::hosts_file();
        let hosts = std::fs::read_to_string(&file).unwrap();
        let hosts = hosts.replace(&format!("\"port\": {was}"), &format!("\"port\": {port}"));
        std::fs::write(&file, hosts).unwrap();
        assert_eq!(remote::hosts(&file).unwrap()[0].port, port);
    }

    /// Another program on the port would be shown as the host, and sent its
    /// pairing code (backlog #648).
    #[test]
    fn a_taken_port_is_named() {
        apart(
            "a_taken_port_is_named",
            "exec /bin/sleep 5",
            async |dir, host| {
                let other = TcpListener::bind("127.0.0.1:0").unwrap();
                let port = other.local_addr().unwrap().port();
                serve(other);
                let was = remote::add_host(&remote::hosts_file(), &host).unwrap().port;
                give(was, port);
                let said = Tunnel::open(&host).await.err().expect("opened").to_string();
                assert!(said.contains(&format!("port {port} ")), "{said}");
                assert!(!dir.join("forwarding").exists(), "forwarded");
            },
        );
    }

    /// The same, taken between the check and `ssh` getting to it.
    #[test]
    fn a_port_taken_while_ssh_connects_is_not_the_tunnel() {
        apart(
            "a_port_taken_while_ssh_connects_is_not_the_tunnel",
            "/bin/sleep 1; echo 'bind: Address already in use' >&2; exit 255",
            async |dir, host| {
                answers_later(dir, &host);
                let said = Tunnel::open(&host).await.err().expect("opened").to_string();
                assert!(
                    said.starts_with("the tunnel to box closed (")
                        && said.ends_with("bind: Address already in use"),
                    "{said}"
                );
            },
        );
    }

    #[test]
    fn a_tunnel_opens_once_ssh_forwards_and_the_web_app_answers() {
        apart(
            "a_tunnel_opens_once_ssh_forwards_and_the_web_app_answers",
            "echo valk-forwarded; exec /bin/sleep 20",
            async |dir, host| {
                let port = answers_later(dir, &host);
                let mut tunnel = Tunnel::open(&host).await.unwrap();
                assert_eq!(tunnel.port, port);
                assert!(tunnel.alive());
            },
        );
    }
}
