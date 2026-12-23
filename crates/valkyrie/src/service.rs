//! What's left of `valk setup web` (retired by ADR-0023): finding the `valk web`
//! service it set up (a systemd user unit on Linux, a launchd agent on macOS, a
//! Task Scheduler task on Windows) so the daemon can stop and remove it, and run
//! the web app as its own child instead.

use anyhow::{Context, Result, bail};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The service's name: the systemd unit, the launchd label, or the task.
#[cfg(target_os = "macos")]
pub const DEFAULT_NAME: &str = "dev.valkyrie.web";
#[cfg(windows)]
pub const DEFAULT_NAME: &str = "Valkyrie web";
#[cfg(not(any(target_os = "macos", windows)))]
pub const DEFAULT_NAME: &str = "valk-web";

/// A service `valk setup web` set up, and what its `valk web` was told.
#[derive(Debug, PartialEq)]
pub struct Unit {
    pub file: PathBuf,
    /// The daemon socket it served (`--socket`).
    pub socket: Option<PathBuf>,
    pub listen: Option<SocketAddr>,
    pub url: Option<String>,
}

/// The service, if one is set up here, whichever daemon it serves.
pub fn installed() -> Option<Unit> {
    let platform = Platform::here()?;
    let file = platform.file(DEFAULT_NAME);
    let bytes = std::fs::read(&file).ok()?;
    Some(platform.unit(file, &bytes))
}

/// The service, if one is set up here for the daemon on `socket`. A test's or a
/// verify run's daemon, on a socket of its own, never touches the user's.
pub fn serving(socket: &Path) -> Option<Unit> {
    installed().filter(|unit| unit.socket.as_deref() == Some(socket))
}

/// Stops the service, keeps it from starting at login, and deletes its file.
/// Only its `valk web` stops, never the daemon and its sessions, which it may
/// have started: the unit has `KillMode=process`, the agent
/// `AbandonProcessGroup`, and on Windows the task is deleted, not ended, since
/// ending it ends its job.
pub fn retire(unit: &Unit) -> Result<()> {
    let platform = Platform::here().context("no service manager here")?;
    platform.stop(DEFAULT_NAME)?;
    match std::fs::remove_file(&unit.file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).context(format!("remove {}", unit.file.display())),
    }
    platform.reload();
    Ok(())
}

enum Platform {
    Systemd,
    Launchd,
    TaskScheduler,
}

impl Platform {
    fn here() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Systemd)
        } else if cfg!(target_os = "macos") {
            Some(Self::Launchd)
        } else if cfg!(windows) {
            Some(Self::TaskScheduler)
        } else {
            None
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        match self {
            Self::Systemd => std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| valkyrie_proto::home_dir().join(".config"))
                .join("systemd/user")
                .join(format!("{name}.service")),
            Self::Launchd => valkyrie_proto::home_dir()
                .join("Library/LaunchAgents")
                .join(format!("{name}.plist")),
            // The task lives in Task Scheduler; this is the definition it came from.
            Self::TaskScheduler => valkyrie_proto::state_dir().join(format!("{name}.xml")),
        }
    }

    /// What the file says the service runs.
    fn unit(&self, file: PathBuf, bytes: &[u8]) -> Unit {
        let words = match self {
            Self::Systemd => systemd_words(&String::from_utf8_lossy(bytes)),
            Self::Launchd => launchd_words(&String::from_utf8_lossy(bytes)),
            Self::TaskScheduler => task_words(&utf16(bytes)),
        };
        let after = |flag: &str| {
            words
                .iter()
                .position(|w| w == flag)
                .and_then(|i| words.get(i + 1).cloned())
        };
        Unit {
            file,
            socket: after("--socket").map(PathBuf::from),
            listen: after("--listen").and_then(|l| l.parse().ok()),
            url: after("--url"),
        }
    }

    /// Stops it and keeps it from starting at login. Not running is fine.
    fn stop(&self, name: &str) -> Result<()> {
        match self {
            Self::Systemd => {
                if let Err(e) = manage("systemctl", &["--user", "disable", "--now", name]) {
                    // Not loaded (its file edited by hand, say) is as good as stopped.
                    let loaded = Command::new("systemctl")
                        .args(["--user", "is-active", "--quiet", name])
                        .status()
                        .is_ok_and(|s| s.success());
                    if loaded {
                        return Err(e);
                    }
                }
            }
            Self::Launchd => {
                let _ = manage("launchctl", &["bootout", &launchd_target(name)]);
            }
            Self::TaskScheduler => {
                let _ = manage("schtasks", &["/Delete", "/TN", name, "/F"]);
            }
        }
        Ok(())
    }

    fn reload(&self) {
        if let Self::Systemd = self {
            let _ = manage("systemctl", &["--user", "daemon-reload"]);
        }
    }
}

/// Runs a service manager command; its own message on failure.
fn manage(program: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("run {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn launchd_domain() -> String {
    #[cfg(unix)]
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    #[cfg(windows)]
    let uid = 0;
    format!("gui/{uid}")
}

fn launchd_target(name: &str) -> String {
    format!("{}/{name}", launchd_domain())
}

/// A Task Scheduler definition's text: UTF-16 with a byte order mark, as `valk
/// setup web` wrote it.
fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| u16::from_le_bytes(b))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_start_matches('\u{feff}')
        .to_owned()
}

/// `ExecStart`'s words, unquoted as systemd reads them.
pub(crate) fn systemd_words(text: &str) -> Vec<String> {
    let Some(line) = text.lines().find_map(|l| l.strip_prefix("ExecStart=")) else {
        return Vec::new();
    };
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(&first) = chars.peek() else { break };
        let quoted = first == '"';
        if quoted {
            chars.next();
        }
        let mut word = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' if quoted => break,
                c if c.is_whitespace() && !quoted => break,
                '\\' => word.extend(chars.next()),
                '%' => {
                    chars.next_if_eq(&'%');
                    word.push('%');
                }
                c => word.push(c),
            }
        }
        words.push(word);
    }
    words
}

/// `ProgramArguments`' strings.
pub(crate) fn launchd_words(text: &str) -> Vec<String> {
    let Some(args) = text
        .split_once("<key>ProgramArguments</key>")
        .and_then(|(_, rest)| rest.split_once("</array>"))
        .map(|(args, _)| args)
    else {
        return Vec::new();
    };
    args.split("<string>")
        .skip(1)
        .filter_map(|s| s.split_once("</string>"))
        .map(|(word, _)| unxml(word))
        .collect()
}

/// The words of the `cmd /c "…"` line in `<Arguments>`, each of which `valk
/// setup web` put in double quotes.
fn task_words(text: &str) -> Vec<String> {
    let Some(args) = text
        .split_once("<Arguments>")
        .and_then(|(_, rest)| rest.split_once("</Arguments>"))
        .map(|(args, _)| unxml(args))
    else {
        return Vec::new();
    };
    let Some((_, line)) = args.split_once("/c \"") else {
        return Vec::new();
    };
    line.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

fn unxml(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(platform: Platform, bytes: &[u8]) -> Unit {
        platform.unit("/f".into(), bytes)
    }

    /// Units as `valk setup web` wrote them.
    #[test]
    fn reads_what_a_systemd_unit_runs() {
        let text = concat!(
            "# Made by `valk setup web`; `valk setup web --remove` takes it away.\n",
            "[Service]\n",
            r#"ExecStart=/home/u/.local/bin/valk --socket "/home/u/My State/run/h.sock" web --listen 0.0.0.0:8790 --url "https://a.ts.net/?q=50%%""#,
            "\nEnvironment=PATH=/usr/bin:/bin\nKillMode=process\n",
        );
        let u = unit(Platform::Systemd, text.as_bytes());
        assert_eq!(
            u.socket.as_deref(),
            Some(Path::new("/home/u/My State/run/h.sock"))
        );
        assert_eq!(u.listen, Some("0.0.0.0:8790".parse().unwrap()));
        assert_eq!(u.url.as_deref(), Some("https://a.ts.net/?q=50%"));
        let plain = unit(
            Platform::Systemd,
            b"ExecStart=/usr/bin/valk --socket /run/h.sock web --listen 127.0.0.1:8790\n",
        );
        assert_eq!(plain.socket.as_deref(), Some(Path::new("/run/h.sock")));
        assert_eq!(plain.url, None);
        assert_eq!(unit(Platform::Systemd, b"[Unit]\n").socket, None);
    }

    #[test]
    fn reads_what_a_launchd_plist_runs() {
        let plist = r#"<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.valkyrie.web</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/local/bin/valk</string>
    <string>--socket</string>
    <string>/Users/u/state/run/h.sock</string>
    <string>web</string>
    <string>--listen</string>
    <string>127.0.0.1:9000</string>
    <string>--url</string>
    <string>https://a.ts.net/?x=1&amp;y=2</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>SHELL</key>
    <string>/bin/zsh</string>
  </dict>
</dict>
</plist>"#;
        let u = unit(Platform::Launchd, plist.as_bytes());
        assert_eq!(
            u.socket.as_deref(),
            Some(Path::new("/Users/u/state/run/h.sock"))
        );
        assert_eq!(u.listen, Some("127.0.0.1:9000".parse().unwrap()));
        assert_eq!(u.url.as_deref(), Some("https://a.ts.net/?x=1&y=2"));
    }

    #[test]
    fn reads_what_a_task_runs() {
        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task><Actions Context="Author"><Exec>
  <Command>conhost.exe</Command>
  <Arguments>--headless cmd.exe /d /v:off /s /c &quot;set &quot;PATH=C:\Windows&quot; &amp;&amp; &quot;C:\Programs\valk.exe&quot; &quot;--socket&quot; &quot;C:\Users\u\run\h.sock&quot; &quot;web&quot; &quot;--listen&quot; &quot;127.0.0.1:8790&quot; &gt;&gt; &quot;C:\log&quot; 2&gt;&amp;1&quot;</Arguments>
</Exec></Actions></Task>"#;
        let bytes: Vec<u8> = [0xfeffu16]
            .into_iter()
            .chain(xml.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let u = unit(Platform::TaskScheduler, &bytes);
        assert_eq!(
            u.socket.as_deref(),
            Some(Path::new(r"C:\Users\u\run\h.sock"))
        );
        assert_eq!(u.listen, Some("127.0.0.1:8790".parse().unwrap()));
        assert_eq!(u.url, None);
    }
}
