//! `valk setup service` (backlog #523): the daemon as a boot service, so
//! scheduled jobs run without anyone logged in. A systemd user unit on Linux
//! (with linger, so it starts at boot), a LaunchAgent on macOS (from login).
//! Windows isn't supported yet: it prints what to do by hand.
//!
//! The service gets PATH, SHELL and your XDG folders from the shell that ran
//! the setup, minus what only that shell's session had, and nothing else: an
//! agent's markers (decision #75) never reach it. It never stops, starts over
//! or replaces a daemon that's already running, which would end its sessions;
//! it says how to switch over instead.
#![cfg_attr(windows, allow(dead_code, unused_imports))]

use anyhow::{Context, Result, bail};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use valkyrie_proto::client::Client;

/// The systemd unit, or the launchd label.
#[cfg(target_os = "macos")]
pub const NAME: &str = "dev.valkyrie.daemon";
#[cfg(not(target_os = "macos"))]
pub const NAME: &str = "valk-daemon";

/// In every file this writes: one without it was written by hand, and is only
/// replaced with `--force`.
const MARKER: &str = "Written by valk setup service";

/// The agents a job can run, looked for on the service's PATH.
const AGENTS: [&str; 3] = ["claude", "codex", "pi"];

pub struct Opts {
    pub print: bool,
    pub uninstall: bool,
    pub force: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Platform {
    Systemd,
    Launchd,
}

impl Platform {
    fn here() -> Option<Self> {
        if cfg!(target_os = "linux") {
            Some(Self::Systemd)
        } else if cfg!(target_os = "macos") {
            Some(Self::Launchd)
        } else {
            None
        }
    }

    fn file(self) -> PathBuf {
        match self {
            Self::Systemd => std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| valkyrie_proto::home_dir().join(".config"))
                .join("systemd/user")
                .join(format!("{NAME}.service")),
            Self::Launchd => valkyrie_proto::home_dir()
                .join("Library/LaunchAgents")
                .join(format!("{NAME}.plist")),
        }
    }
}

/// What the service runs, and with what.
#[derive(Debug, PartialEq)]
struct Spec {
    exe: PathBuf,
    /// Only when it isn't the default one, which the daemon finds itself.
    socket: Option<PathBuf>,
    env: Vec<(String, String)>,
    log: PathBuf,
}

impl Spec {
    fn args(&self) -> Vec<String> {
        let mut args = vec![self.exe.to_string_lossy().into_owned()];
        if let Some(socket) = &self.socket {
            args.push("--socket".into());
            args.push(socket.to_string_lossy().into_owned());
        }
        args.extend(["daemon".into(), "--service".into()]);
        args
    }

    fn path(&self) -> OsString {
        self.env
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.into())
            .unwrap_or_default()
    }

    fn render(&self, platform: Platform) -> String {
        match platform {
            Platform::Systemd => self.systemd(),
            Platform::Launchd => self.plist(),
        }
    }

    fn systemd(&self) -> String {
        let exec: Vec<String> = self.args().iter().map(|a| systemd_quote(a)).collect();
        let mut out = format!(
            "# {MARKER} (backlog #523). `valk setup service --uninstall` removes it.\n\
             [Unit]\n\
             Description=Valkyrie daemon\n\
             \n\
             [Service]\n\
             Type=simple\n\
             ExecStart={}\n",
            exec.join(" ")
        );
        for (key, value) in &self.env {
            out.push_str(&format!(
                "Environment={}\n",
                systemd_quote(&format!("{key}={value}"))
            ));
        }
        out.push_str(&format!(
            "StandardOutput=append:{log}\n\
             StandardError=append:{log}\n\
             Restart=on-failure\n\
             RestartSec=5\n\
             # Stopping it stops the daemon only, as killing it from a shell does.\n\
             KillMode=process\n\
             \n\
             [Install]\n\
             WantedBy=default.target\n",
            log = systemd_escape(&self.log.to_string_lossy()).replace(' ', "\\x20")
        ));
        out
    }

    fn plist(&self) -> String {
        let string = |s: &str| format!("<string>{}</string>", xml(s));
        let args: Vec<String> = self
            .args()
            .iter()
            .map(|a| format!("\t\t{}\n", string(a)))
            .collect();
        let env: Vec<String> = self
            .env
            .iter()
            .map(|(k, v)| format!("\t\t<key>{}</key>\n\t\t{}\n", xml(k), string(v)))
            .collect();
        let log = string(&self.log.to_string_lossy());
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <!-- {MARKER} (backlog #523). `valk setup service --uninstall` removes it. -->\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\t{label}\n\
             \t<key>ProgramArguments</key>\n\t<array>\n{args}\t</array>\n\
             \t<key>EnvironmentVariables</key>\n\t<dict>\n{env}\t</dict>\n\
             \t<key>RunAtLoad</key>\n\t<true/>\n\
             \t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\
             \t<key>AbandonProcessGroup</key>\n\t<true/>\n\
             \t<key>StandardOutPath</key>\n\t{log}\n\
             \t<key>StandardErrorPath</key>\n\t{log}\n\
             </dict>\n\
             </plist>\n",
            label = string(NAME),
            args = args.concat(),
            env = env.concat(),
        )
    }
}

/// `%` and `$` as systemd reads them literally.
fn systemd_escape(s: &str) -> String {
    s.replace('%', "%%").replace('$', "$$")
}

/// One word for `ExecStart=` or `Environment=`: in double quotes, with `\` and
/// `"` escaped and specifiers doubled.
fn systemd_quote(s: &str) -> String {
    let inner = systemd_escape(s).replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{inner}\"")
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// PATH as the service should have it: `path` without what only this shell's
/// session put there (anything under a temp or runtime folder, a folder named
/// for a session's id, a relative entry, a folder that's gone), each folder
/// once, then `extra` where it's missing.
fn clean_path(
    path: &OsStr,
    temp_roots: &[PathBuf],
    extra: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(path).chain(extra.iter().cloned()) {
        let keep = dir.is_absolute()
            && !temp_roots.iter().any(|root| dir.starts_with(root))
            && !dir.components().any(|c| session_id(c.as_os_str()))
            && exists(&dir)
            && !out.contains(&dir);
        if keep {
            out.push(dir);
        }
    }
    out
}

/// A folder named for one session: 16 or more hex digits, or a UUID (an
/// agent's per-session tool folder, `~/.claude/rm-guard/<hash>`).
fn session_id(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    let hex = name.chars().filter(|c| c.is_ascii_hexdigit()).count();
    hex >= 16 && name.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn temp_roots() -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/tmp"),
        PathBuf::from("/var/tmp"),
        PathBuf::from("/private/tmp"),
        PathBuf::from("/private/var/folders"),
        PathBuf::from("/var/folders"),
    ];
    for var in ["TMPDIR", "XDG_RUNTIME_DIR"] {
        if let Some(dir) = std::env::var_os(var).map(PathBuf::from)
            && dir.is_absolute()
            && dir != Path::new("/")
        {
            roots.push(dir);
        }
    }
    roots
}

/// The valk the service should run: the one on PATH that is this binary, as
/// PATH names it (a symlink such as `~/.local/bin/valk` stays one, so an
/// upgrade that moves it carries the service along), else this binary.
fn valk_exe() -> Result<PathBuf> {
    let me = std::env::current_exe()?;
    let real = me.canonicalize().unwrap_or_else(|_| me.clone());
    let name = if cfg!(windows) { "valk.exe" } else { "valk" };
    let on_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|p| p.is_absolute() && p.canonicalize().is_ok_and(|c| c == real));
    Ok(on_path.unwrap_or(me))
}

/// Your login shell from the password database: an agent's shell may differ.
#[cfg(unix)]
fn login_shell() -> Option<String> {
    use std::ffi::CStr;
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut out = std::ptr::null_mut();
    // SAFETY: all pointers are valid for the call; `out` is null on failure.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut out,
        )
    };
    if rc != 0 || out.is_null() || pwd.pw_shell.is_null() {
        return None;
    }
    // SAFETY: pw_shell points into `buf`, NUL-terminated by getpwuid_r.
    let shell = unsafe { CStr::from_ptr(pwd.pw_shell) }.to_string_lossy();
    shell.starts_with('/').then(|| shell.into_owned())
}

#[cfg(not(unix))]
fn login_shell() -> Option<String> {
    None
}

fn spec(socket: &Path, platform: Platform) -> Result<Spec> {
    let exe = valk_exe()?;
    let mut extra = Vec::new();
    if let Some(dir) = exe.parent() {
        extra.push(dir.to_owned());
    }
    if platform == Platform::Launchd {
        // launchd starts agents with /usr/bin:/bin:/usr/sbin:/sbin only.
        extra.extend(
            ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].map(PathBuf::from),
        );
    }
    let path = clean_path(
        &std::env::var_os("PATH").unwrap_or_default(),
        &temp_roots(),
        &extra,
        Path::is_dir,
    );
    let mut env = vec![(
        "PATH".to_owned(),
        std::env::join_paths(&path)?.to_string_lossy().into_owned(),
    )];
    if let Some(shell) = login_shell().or_else(|| std::env::var("SHELL").ok()) {
        env.push(("SHELL".into(), shell));
    }
    // The daemon's state, settings and data follow these: without them the
    // service would be a second, empty daemon beside yours.
    for var in [
        "XDG_STATE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
    ] {
        if let Ok(value) = std::env::var(var)
            && Path::new(&value).is_absolute()
        {
            env.push((var.into(), value));
        }
    }
    let socket = std::path::absolute(socket)?;
    Ok(Spec {
        exe,
        socket: (socket != valkyrie_proto::default_socket_path()).then_some(socket),
        env,
        log: valkyrie_proto::state_dir().join("daemon.log"),
    })
}

pub async fn run(socket: &Path, opts: Opts) -> Result<()> {
    let Some(platform) = Platform::here() else {
        println!(
            "valk setup service isn't supported here yet: only systemd (Linux) and launchd \
             (macOS). On Windows, to run the daemon without a login by hand: in Task Scheduler, create a task that runs\n  \
             valk daemon --service\n\
             as you, \"Run whether user is logged on or not\", triggered \"At startup\", with \
             \"Stop the task if it runs longer than\" turned off."
        );
        return Ok(());
    };
    run_on(platform, socket, opts).await
}

async fn run_on(platform: Platform, socket: &Path, opts: Opts) -> Result<()> {
    if opts.uninstall {
        return uninstall(platform, opts.print);
    }
    let spec = spec(socket, platform)?;
    let file = platform.file();
    let text = spec.render(platform);
    let mut warnings = warnings(&spec, socket);
    let linger = platform == Platform::Systemd && !linger_on();
    if opts.print {
        println!("# {}\n{text}", file.display());
        for line in commands(platform) {
            println!("would run: {line}");
        }
        if linger {
            warnings.insert(0, linger_warning());
        }
        print_warnings(&warnings);
        return Ok(());
    }
    if let Ok(old) = std::fs::read_to_string(&file)
        && old != text
        && !old.contains(MARKER)
        && !opts.force
    {
        bail!(
            "{} is already there and valk didn't write it. What it has now:\n\n{old}\n\
             What valk would write:\n\n{text}\n\
             Run again with --force to replace it.",
            file.display()
        );
    }
    let dir = file.parent().context("service file has no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    // Private, as the client keeps it: the log records full command lines.
    if let Some(dir) = spec.log.parent() {
        valkyrie_proto::private_dir_all(dir)?;
    }
    valkyrie_proto::private_file()
        .create(true)
        .append(true)
        .open(&spec.log)
        .with_context(|| format!("open {}", spec.log.display()))?;
    std::fs::write(&file, &text).with_context(|| format!("write {}", file.display()))?;
    println!("wrote {}", file.display());
    match platform {
        Platform::Systemd => {
            manage("systemctl", &["--user", "daemon-reload"])?;
            manage("systemctl", &["--user", "enable", NAME])?;
            println!("enabled {NAME}: it starts at boot");
        }
        Platform::Launchd => {
            let target = launchd_target();
            // Loaded already (an earlier setup): load the new file at next login.
            let _ = manage("launchctl", &["enable", &target]);
            println!("{NAME} starts at login");
        }
    }
    let running = Client::connect(socket).await.is_ok();
    let in_service = service_pid(platform).is_some();
    match (running, in_service) {
        (false, _) => {
            match platform {
                Platform::Systemd => manage("systemctl", &["--user", "start", NAME])?,
                Platform::Launchd => {
                    // An earlier setup's agent may be loaded with the old file.
                    // Nothing runs from it (no daemon answers), so unloading
                    // ends nothing.
                    let _ = manage("launchctl", &["bootout", &launchd_target()]);
                    manage(
                        "launchctl",
                        &["bootstrap", &launchd_domain(), &file.to_string_lossy()],
                    )?
                }
            }
            println!("started the daemon as {NAME}");
        }
        (true, true) => println!(
            "the daemon already runs as {NAME}; it keeps its old settings until it next \
             starts (`valk upgrade` keeps them too). To start it over now, from a plain \
             terminal, not an agent's (this ends its sessions): {}",
            restart_command(platform)
        ),
        (true, false) => println!(
            "a daemon is already running outside the service, so it was left alone; the \
             service takes over at the next {}. To switch now, from a plain terminal, not an \
             agent's (this ends its sessions): stop it with `pkill -f 'valk --socket {} daemon'`, \
             then {}",
            match platform {
                Platform::Systemd => "boot",
                Platform::Launchd => "login",
            },
            std::path::absolute(socket)
                .unwrap_or_else(|_| socket.to_owned())
                .display(),
            start_command(platform)
        ),
    }
    if linger {
        offer_linger(&mut warnings);
    }
    print_warnings(&warnings);
    Ok(())
}

fn uninstall(platform: Platform, print: bool) -> Result<()> {
    let file = platform.file();
    if !file.exists() {
        println!("{NAME} isn't installed ({} isn't there)", file.display());
        return Ok(());
    }
    if print {
        println!(
            "would turn {NAME} off at {} and delete {}; a daemon it's running keeps running",
            match platform {
                Platform::Systemd => "boot",
                Platform::Launchd => "login",
            },
            file.display()
        );
        return Ok(());
    }
    // Never stopped: that would end the daemon's sessions.
    match platform {
        Platform::Systemd => {
            manage("systemctl", &["--user", "disable", NAME])?;
            std::fs::remove_file(&file).with_context(|| format!("remove {}", file.display()))?;
            manage("systemctl", &["--user", "daemon-reload"])?;
        }
        Platform::Launchd => {
            let _ = manage("launchctl", &["disable", &launchd_target()]);
            std::fs::remove_file(&file).with_context(|| format!("remove {}", file.display()))?;
        }
    }
    println!("removed {}", file.display());
    if service_pid(platform).is_some() {
        println!(
            "the daemon it started keeps running, with its sessions, until it stops; it \
             won't start again at {}",
            match platform {
                Platform::Systemd => "boot",
                Platform::Launchd => "login",
            }
        );
    }
    Ok(())
}

/// What a run without `--print` would run after writing the file.
fn commands(platform: Platform) -> Vec<String> {
    match platform {
        Platform::Systemd => vec![
            "systemctl --user daemon-reload".into(),
            format!("systemctl --user enable {NAME}"),
            format!("systemctl --user start {NAME}   (only when no daemon is running)"),
        ],
        Platform::Launchd => vec![format!(
            "launchctl bootstrap {} {}   (only when no daemon is running)",
            launchd_domain(),
            platform.file().display()
        )],
    }
}

fn start_command(platform: Platform) -> String {
    match platform {
        Platform::Systemd => format!("systemctl --user start {NAME}"),
        Platform::Launchd => format!(
            "launchctl bootstrap {} {}",
            launchd_domain(),
            platform.file().display()
        ),
    }
}

fn restart_command(platform: Platform) -> String {
    match platform {
        Platform::Systemd => format!("systemctl --user restart {NAME}"),
        Platform::Launchd => format!("launchctl kickstart -k {}", launchd_target()),
    }
}

/// What the service would trip on: an agent you can run here that it can't
/// find, and what the stored jobs need (`valkyrie_daemon::service_warnings`).
fn warnings(spec: &Spec, socket: &Path) -> Vec<String> {
    let path = spec.path();
    let on = |p: &OsStr, name: &str| std::env::split_paths(p).any(|d| d.join(name).is_file());
    let here = std::env::var_os("PATH").unwrap_or_default();
    let mut out: Vec<String> = AGENTS
        .iter()
        .filter(|a| on(&here, a) && !on(&path, a))
        .map(|a| format!("{a} is on your PATH but not the service's: its folder was left out"))
        .collect();
    let socket = std::path::absolute(socket).unwrap_or_else(|_| socket.to_owned());
    out.extend(valkyrie_daemon::service_warnings(
        &valkyrie_proto::state_dir(),
        &socket,
        &path,
    ));
    out
}

fn print_warnings(warnings: &[String]) {
    for w in warnings {
        eprintln!("warning: {w}");
    }
}

/// Whether systemd keeps your user manager, and so the service, running
/// without a login.
fn linger_on() -> bool {
    let Some(user) = user_name() else {
        return false;
    };
    Path::new("/var/lib/systemd/linger").join(&user).exists()
        || Command::new("loginctl")
            .args(["show-user", &user, "--property=Linger", "--value"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
}

fn user_name() -> Option<String> {
    std::env::var("USER")
        .ok()
        .or_else(|| std::env::var("LOGNAME").ok())
        .filter(|u| !u.is_empty())
}

fn linger_warning() -> String {
    "linger is off: the service starts at your first login, not at boot, and stops at your \
     last logout. Turn it on with: loginctl enable-linger"
        .into()
}

/// Asks to turn linger on, at a terminal only: an agent's shell isn't one,
/// and that's the user's call.
fn offer_linger(warnings: &mut Vec<String>) {
    use std::io::{BufRead, IsTerminal, Write};
    let asked = std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
        && {
            eprint!(
                "linger is off: the service would wait for your login. Turn it on now (loginctl enable-linger)? [y/N] "
            );
            let _ = std::io::stderr().flush();
            let mut answer = String::new();
            let _ = std::io::stdin().lock().read_line(&mut answer);
            matches!(answer.trim(), "y" | "Y" | "yes")
        };
    if asked {
        match manage("loginctl", &["enable-linger"]) {
            Ok(()) => {
                println!("linger is on");
                return;
            }
            Err(e) => warnings.insert(0, format!("{e:#}")),
        }
    }
    warnings.insert(0, linger_warning());
}

/// The service's daemon's pid, when the service is running one.
fn service_pid(platform: Platform) -> Option<u32> {
    let out = match platform {
        Platform::Systemd => Command::new("systemctl")
            .args(["--user", "show", "--property=MainPID", "--value", NAME])
            .output(),
        Platform::Launchd => Command::new("launchctl")
            .args(["print", &launchd_target()])
            .output(),
    }
    .ok()
    .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = match platform {
        Platform::Systemd => text.trim().parse().ok(),
        Platform::Launchd => text
            .lines()
            .find_map(|l| l.trim().strip_prefix("pid = "))
            .and_then(|p| p.trim().parse().ok()),
    };
    pid.filter(|&p| p != 0)
}

/// When the service is set up here for the daemon on `socket`, asks its
/// service manager to start it, and says whether that went: a client that
/// finds no daemon then gets the service's, with the service's environment,
/// not one of its own beside it (backlog #523).
pub fn start_installed(socket: &Path) -> bool {
    Platform::here().is_some_and(|platform| start_installed_on(platform, socket))
}

fn start_installed_on(platform: Platform, socket: &Path) -> bool {
    let file = platform.file();
    let Ok(text) = std::fs::read_to_string(&file) else {
        return false;
    };
    if !text.contains(MARKER) {
        return false;
    }
    let words = match platform {
        Platform::Systemd => crate::service::systemd_words(&text),
        Platform::Launchd => crate::service::launchd_words(&text),
    };
    let serves = words
        .iter()
        .position(|w| w == "--socket")
        .and_then(|i| words.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(valkyrie_proto::default_socket_path);
    let socket = std::path::absolute(socket).unwrap_or_else(|_| socket.to_owned());
    if serves != socket {
        return false;
    }
    let started = match platform {
        Platform::Systemd => manage("systemctl", &["--user", "start", "--no-block", NAME]),
        Platform::Launchd => manage("launchctl", &["kickstart", &launchd_target()]).or_else(|_| {
            manage(
                "launchctl",
                &["bootstrap", &launchd_domain(), &file.to_string_lossy()],
            )
        }),
    };
    started.is_ok()
}

/// How long a client waits on a service it started before starting a daemon
/// itself.
pub const START_WAIT: Duration = Duration::from_secs(5);

fn launchd_domain() -> String {
    #[cfg(unix)]
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    #[cfg(windows)]
    let uid = 0;
    format!("gui/{uid}")
}

fn launchd_target() -> String {
    format!("{}/{NAME}", launchd_domain())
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

#[cfg(all(test, unix))]
mod setup_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            exe: PathBuf::from("/home/me/.local/bin/valk"),
            socket: None,
            env: vec![
                ("PATH".into(), "/home/me/.local/bin:/usr/bin".into()),
                ("SHELL".into(), "/usr/bin/fish".into()),
            ],
            log: PathBuf::from("/home/me/.local/state/valkyrie/daemon.log"),
        }
    }

    // Unix paths: on Windows they aren't absolute, and the service isn't set up there.
    #[cfg(unix)]
    #[test]
    fn session_folders_and_temp_dirs_leave_path() {
        let path = std::env::join_paths([
            "/home/me/.claude/rm-guard/ebc85de14f8293952396c378ec95091e",
            "/home/me/.local/bin",
            "relative/bin",
            "/tmp/claude-1000/shims",
            "/run/user/1000/fnm_multishells/123_456/bin",
            "/usr/bin",
            "/gone",
            "/usr/bin",
        ])
        .unwrap();
        let kept = clean_path(
            &path,
            &[PathBuf::from("/tmp"), PathBuf::from("/run/user/1000")],
            &[
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/bin"),
            ],
            |p| p != Path::new("/gone"),
        );
        assert_eq!(
            kept,
            ["/home/me/.local/bin", "/usr/bin", "/opt/homebrew/bin"].map(PathBuf::from)
        );
    }

    #[test]
    fn a_session_id_is_long_hex_or_a_uuid() {
        assert!(session_id(OsStr::new("ebc85de14f8293952396c378ec95091e")));
        assert!(session_id(OsStr::new(
            "0f45fe03-c9d3-44cc-82d5-827909e71a14"
        )));
        assert!(!session_id(OsStr::new("bin")));
        assert!(!session_id(OsStr::new("deadbeef")));
        assert!(!session_id(OsStr::new("node-v22.11.0-linux-x64")));
    }

    #[test]
    fn the_systemd_unit_runs_the_daemon_with_only_what_it_was_given() {
        let unit = spec().systemd();
        assert!(unit.starts_with(&format!("# {MARKER}")));
        assert!(unit.contains("ExecStart=\"/home/me/.local/bin/valk\" \"daemon\" \"--service\"\n"));
        assert!(unit.contains("Environment=\"PATH=/home/me/.local/bin:/usr/bin\"\n"));
        assert!(unit.contains("Environment=\"SHELL=/usr/bin/fish\"\n"));
        assert!(unit.contains("Restart=on-failure\n"));
        assert!(unit.contains("KillMode=process\n"));
        assert!(unit.contains("StandardOutput=append:/home/me/.local/state/valkyrie/daemon.log\n"));
        assert!(unit.contains("WantedBy=default.target\n"));
        // The client reads the socket back from it the way systemd would.
        let words = crate::service::systemd_words(&unit);
        assert_eq!(words, ["/home/me/.local/bin/valk", "daemon", "--service"]);
    }

    #[test]
    fn systemd_quoting_survives_odd_paths() {
        let mut odd = spec();
        odd.exe = PathBuf::from("/home/me/my bin/va\"lk%");
        odd.socket = Some(PathBuf::from("/run/user/1000/v/d.sock"));
        let unit = odd.systemd();
        assert_eq!(
            crate::service::systemd_words(&unit),
            [
                "/home/me/my bin/va\"lk%",
                "--socket",
                "/run/user/1000/v/d.sock",
                "daemon",
                "--service"
            ]
        );
    }

    #[test]
    fn the_plist_keeps_the_daemon_alive_with_its_path() {
        let mut s = spec();
        s.env[0].1 = "/opt/homebrew/bin:/usr/bin&co".into();
        let plist = s.plist();
        assert!(plist.contains(MARKER));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(plist.contains("<key>SuccessfulExit</key>\n\t\t<false/>"));
        assert!(
            plist.contains(
                "<key>PATH</key>\n\t\t<string>/opt/homebrew/bin:/usr/bin&amp;co</string>"
            )
        );
        assert_eq!(
            crate::service::launchd_words(&plist),
            ["/home/me/.local/bin/valk", "daemon", "--service"]
        );
    }
}
