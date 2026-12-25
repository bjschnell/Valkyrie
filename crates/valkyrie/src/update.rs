//! `valk upgrade` for a release build: fetch the release for this platform and put it
//! in place of this binary; `main::upgrade` then hands the daemon to it. Downloads go
//! through `curl` and archives through `tar`, which every platform a release ships for
//! carries (Windows since 10 1803), so valk links no TLS of its own.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = valkyrie_context::project::VALKYRIE_REPO;
/// The commit a release build was made from (release.yml sets it); a build from
/// source has none and never downloads a release over itself.
const COMMIT: Option<&str> = option_env!("VALK_COMMIT");
const TARGET: &str = env!("VALK_TARGET");
pub const VERSION: &str = env!("VALK_LONG_VERSION");
/// `edge` on a build of the rolling pre-release (edge.yml); unset on a versioned one.
const CHANNEL: Option<&str> = option_env!("VALK_CHANNEL");
/// The tag edge.yml moves to each new build of main.
const EDGE: &str = "edge";

/// Which releases a plain `valk upgrade` follows: the one this binary came from, so a
/// machine moved onto edge stays there until `--stable` moves it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Versioned releases: GitHub's latest.
    Stable,
    /// The rolling `edge` pre-release, rebuilt from every push to main.
    Edge,
}

impl Channel {
    fn ours() -> Channel {
        match CHANNEL {
            Some(EDGE) => Channel::Edge,
            _ => Channel::Stable,
        }
    }
}

/// The tag to look up (`None`: the latest versioned release) and the channel the
/// build installed from it follows.
fn wanted(tag: Option<&str>, channel: Option<Channel>, ours: Channel) -> (Option<&str>, Channel) {
    match (tag, channel.unwrap_or(ours)) {
        (Some(EDGE), _) | (None, Channel::Edge) => (Some(EDGE), Channel::Edge),
        (Some(tag), _) => (Some(tag), Channel::Stable),
        (None, Channel::Stable) => (None, Channel::Stable),
    }
}

#[derive(Debug)]
struct Release {
    tag: String,
    /// What the tag points at. Releases before semver were replaced by moving
    /// their tag, so the commit, not the name, says whether this binary is the
    /// release's.
    commit: String,
}

/// Runs `curl` with these arguments and returns what it printed.
type Get<'a> = &'a dyn Fn(&[&str]) -> Result<Vec<u8>>;

/// The running build and what it updates through; tests put their own in place.
struct Build<'a> {
    /// The commit it was made from.
    commit: &'a str,
    channel: Channel,
    get: Get<'a>,
    /// Where its binary is. Only asked when installing: once another valk replaced
    /// the file, the path can't be resolved, and looking must still work.
    exe: &'a dyn Fn() -> Result<PathBuf>,
}

impl Build<'static> {
    /// This one; `None` for a build from source.
    fn ours() -> Option<Self> {
        Some(Build {
            commit: COMMIT?,
            channel: Channel::ours(),
            get: &curl,
            exe: &|| Ok(valkyrie_proto::canonical(&std::env::current_exe()?)?),
        })
    }
}

/// What `valk upgrade` does once the binary is settled.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Hand the daemon to this binary (`None`: the one running).
    Handoff(Option<PathBuf>),
    /// This is the release already; the daemon may still run an older one.
    Current,
    /// Nothing more (a check, or the release's builds aren't up yet).
    Stop,
}

/// Brings this binary up to the release `tag`, or else the newest on `channel`
/// (default: the one this build follows). With `check`, only reports.
pub fn update(check: bool, tag: Option<&str>, channel: Option<Channel>) -> Result<Next> {
    let Some(ours) = Build::ours() else {
        let note = "this valk was built from source, so it updates with its checkout \
                    (git pull, then ./install.sh)";
        if check || tag.is_some() || channel.is_some() {
            bail!("{note}");
        }
        println!("{note}; switching the daemon to it as it is");
        return Ok(Next::Handoff(None));
    };
    update_build(&ours, check, tag, channel)
}

fn update_build(
    ours: &Build,
    check: bool,
    tag: Option<&str>,
    channel: Option<Channel>,
) -> Result<Next> {
    // What installs it, for `check`: the flags that picked it.
    let how = match (tag, channel) {
        (Some(tag), _) => format!("valk upgrade --tag {tag}"),
        (None, Some(Channel::Edge)) if ours.channel != Channel::Edge => {
            "valk upgrade --edge".to_owned()
        }
        (None, Some(Channel::Stable)) if ours.channel != Channel::Stable => {
            "valk upgrade --stable".to_owned()
        }
        _ => "valk upgrade".to_owned(),
    };
    let (tag, channel) = wanted(tag, channel, ours.channel);
    let release = find(ours.get, tag)?;
    let short = &release.commit[..7];
    // A versioned release and edge can be built from the same commit; switching
    // channels still swaps the binary, since that's what remembers the channel.
    if release.commit == ours.commit && channel == ours.channel {
        println!("valk {VERSION} is the {} release", release.tag);
        return Ok(Next::Current);
    }
    if check {
        println!(
            "{} ({short}) is out; this is valk {VERSION}. `{how}` installs it",
            release.tag
        );
        return Ok(Next::Stop);
    }
    println!("downloading {} ({short}) for {TARGET}", release.tag);
    install(ours, &release)
}

/// How this build updates itself (backlog #377, #473): `edge` downloads each new
/// edge release, `stable` each new versioned release, and `source` pulls and
/// builds its checkout. Windows can't, having no handoff to switch through.
pub fn follows() -> Option<&'static str> {
    if cfg!(windows) {
        return None;
    }
    match (COMMIT, Channel::ours()) {
        (None, _) => Some("source"),
        (Some(_), Channel::Edge) => Some("edge"),
        (Some(_), Channel::Stable) => Some("stable"),
    }
}

/// What following this build's channel found (backlog #377).
#[derive(Debug, PartialEq)]
pub enum Edge {
    /// This binary is the channel's newest build already, from this commit.
    Current(String),
    /// The channel moved to `commit`, but its builds aren't uploaded yet.
    NotUp(String),
    /// The channel is still at `commit`, which the daemon couldn't switch to before.
    Failed(String),
    /// The build of `commit`, tagged `tag`, is in place of this binary, at `exe`.
    Ready {
        exe: PathBuf,
        commit: String,
        tag: String,
    },
}

/// Puts the newest build on this binary's channel (edge, or the latest versioned
/// release) in place of it when the channel has moved past it, unless it's still
/// at `failed`, a commit the daemon couldn't switch to.
pub fn follow_channel(failed: Option<&str>) -> Result<Edge> {
    let ours = Build::ours().context("a build from source doesn't download releases")?;
    follow_build(&ours, failed)
}

fn follow_build(ours: &Build, failed: Option<&str>) -> Result<Edge> {
    let (tag, _) = wanted(None, None, ours.channel);
    let release = find(ours.get, tag)?;
    if release.commit == ours.commit {
        return Ok(Edge::Current(release.commit));
    }
    if failed == Some(release.commit.as_str()) {
        return Ok(Edge::Failed(release.commit));
    }
    match install(ours, &release)? {
        Next::Handoff(Some(exe)) => Ok(Edge::Ready {
            exe,
            commit: release.commit,
            tag: release.tag,
        }),
        _ => Ok(Edge::NotUp(release.commit)),
    }
}

/// The newest release on this build's channel when it isn't this build, as
/// `v0.0.2 (abc1234)` or `edge (abc1234)`: the TUI's notice. GitHub is asked at most
/// once a day, the answer kept in `<state>/update-check` (`update-check-edge` for
/// edge). Quiet: a failure is no notice, and a build from source never asks.
pub fn newer_release() -> Option<String> {
    newer_than(&Build::ours()?, &valkyrie_proto::state_dir())
}

fn newer_than(ours: &Build, state: &Path) -> Option<String> {
    const DAY: u64 = 24 * 60 * 60;
    let (tag, _) = wanted(None, None, ours.channel);
    let file = state.join(match tag {
        Some(EDGE) => "update-check-edge",
        _ => "update-check",
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let kept = std::fs::read_to_string(&file).ok().and_then(|text| {
        let mut words = text.split_whitespace();
        let at: u64 = words.next()?.parse().ok()?;
        let (commit, tag) = (words.next()?.to_owned(), words.next()?.to_owned());
        (now.saturating_sub(at) < DAY).then_some(Release { tag, commit })
    });
    let latest = match kept {
        Some(latest) => latest,
        None => {
            let latest = find(ours.get, tag).ok()?;
            let _ = std::fs::write(&file, format!("{now} {} {}\n", latest.commit, latest.tag));
            latest
        }
    };
    (latest.commit != ours.commit).then(|| format!("{} ({})", latest.tag, &latest.commit[..7]))
}

fn find(get: Get, tag: Option<&str>) -> Result<Release> {
    let tag = match tag {
        Some(tag) => tag.to_owned(),
        None => {
            let json = get(&[&format!(
                "https://api.github.com/repos/{REPO}/releases/latest"
            )])?;
            let info: serde_json::Value =
                serde_json::from_slice(&json).context("reading GitHub's release info")?;
            info["tag_name"]
                .as_str()
                .context("GitHub named no latest release")?
                .to_owned()
        }
    };
    ensure!(
        tag == EDGE
            || tag.starts_with('v')
                && tag[1..]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)),
        "{tag:?} isn't a release tag such as v0.0.2 or edge"
    );
    let commit = get(&[
        "-H",
        "Accept: application/vnd.github.sha",
        &format!("https://api.github.com/repos/{REPO}/commits/{tag}"),
    ])
    .with_context(|| match tag.as_str() {
        EDGE => "there is no edge release yet: edge.yml makes one after the next push to main"
            .to_owned(),
        _ => format!("there is no release {tag}"),
    })?;
    let commit = String::from_utf8_lossy(&commit).trim().to_owned();
    ensure!(
        commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "GitHub gave no commit for {tag}"
    );
    Ok(Release { tag, commit })
}

/// Downloads and checks the release, then puts it where this binary is.
fn install(ours: &Build, release: &Release) -> Result<Next> {
    let exe = (ours.exe)()?;
    let dir = exe.parent().context("this binary has no directory")?;
    // Beside the binary, so moving it into place stays on one filesystem.
    let work = dir.join(format!(".valk-upgrade-{}", std::process::id()));
    std::fs::create_dir_all(&work)
        .with_context(|| format!("can't write beside {}", exe.display()))?;
    let result = fetch(ours.get, release, &work).and_then(|new| {
        let version = version_of(&new)?;
        // A tag moved under an old release (before semver, which never moves one)
        // can still serve the build this already is until its builds are uploaded.
        if version == VERSION {
            println!(
                "{}'s builds for {} aren't up yet, so this is still the newest; \
                 try again in a few minutes",
                release.tag,
                &release.commit[..7]
            );
            return Ok(Next::Stop);
        }
        let installed = place(&new, &exe, &release.tag)?;
        println!("installed valk {version} at {}", installed.display());
        Ok(Next::Handoff(Some(installed)))
    });
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn fetch(get: Get, release: &Release, work: &Path) -> Result<PathBuf> {
    // Linux releases are static (musl) whatever this was built as.
    let target = TARGET.replace("-linux-gnu", "-linux-musl");
    let name = if cfg!(windows) {
        format!("valk-{target}.zip")
    } else {
        format!("valk-{target}.tar.gz")
    };
    let url = format!(
        "https://github.com/{REPO}/releases/download/{}/{name}",
        release.tag
    );
    let archive = work.join(&name);
    get(&["-o", &archive.to_string_lossy(), &url])?;
    let sums = get(&[&format!("{url}.sha256")])?;
    let want = String::from_utf8_lossy(&sums)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let digest = Sha256::digest(std::fs::read(&archive)?);
    let got: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    ensure!(
        got == want,
        "checksum mismatch for {name}; nothing was changed"
    );
    // GNU tar, bsdtar and Windows' tar.exe (bsdtar, which reads zip) all detect the
    // format themselves.
    let status = Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(work)
        .status()
        .context("unpacking needs tar")?;
    ensure!(status.success(), "couldn't unpack {name}");
    let new = work.join(if cfg!(windows) { "valk.exe" } else { "valk" });
    ensure!(new.is_file(), "{name} has no valk in it");
    Ok(new)
}

/// What `new --version` says, after `valk `; also proves the download runs here.
fn version_of(new: &Path) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))?;
    }
    let out = Command::new(new).arg("--version").output()?;
    ensure!(out.status.success(), "the downloaded valk doesn't run here");
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.trim().trim_start_matches("valk ").to_owned())
}

/// A rename over the old binary: the daemon and any open TUI keep running the file
/// they already have open, and the next exec gets the new one.
#[cfg(unix)]
fn place(new: &Path, exe: &Path, _tag: &str) -> Result<PathBuf> {
    std::fs::rename(new, exe).with_context(|| format!("couldn't replace {}", exe.display()))?;
    Ok(exe.to_owned())
}

/// Makes `valk` run `installed` from now on, once the daemon took it. On Unix it
/// already does.
#[cfg(unix)]
pub fn activate(_installed: &Path) -> Result<()> {
    Ok(())
}

/// The install directory a Windows valk.exe belongs to. A running .exe can't be
/// replaced, so install.ps1 gives each version its own directory,
/// `<dir>\versions\<tag>-<32 hex>\valk.exe`, and `<dir>\valk.cmd` runs the current
/// one; that layout is `exe`'s own when it sits in one. A bare `<dir>\valk.exe` is the
/// one the desktop app places (or one `valk.cmd` already shadows): its directory
/// is taken when `valk.cmd` is there, or when it is `default_dir`, where the app puts
/// it. Anything else is somebody's own build, left alone.
#[cfg(any(windows, test))]
fn install_dir<'a>(exe: &'a Path, default_dir: Option<&Path>) -> Option<&'a Path> {
    let parent = exe.parent()?;
    let versioned = parent
        .parent()
        .filter(|v| {
            v.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("versions"))
        })
        .and_then(Path::parent)
        .filter(|dir| dir.join("valk.cmd").is_file());
    versioned.or_else(|| {
        (parent.join("valk.cmd").is_file() || default_dir == Some(parent)).then_some(parent)
    })
}

/// `<dir>\versions\<name>-<32 hex>`, as long as install.ps1's GUID, so the launcher
/// keeps its length for a cmd.exe still running it: cmd reads a batch file again, by
/// offset, after each command.
#[cfg(any(windows, test))]
fn version_dir(dir: &Path, name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    dir.join("versions").join(format!("{name}-{nanos:032x}"))
}

#[cfg(windows)]
fn place(new: &Path, exe: &Path, tag: &str) -> Result<PathBuf> {
    let default_dir = std::env::var_os("LOCALAPPDATA")
        .map(|local| Path::new(&local).join("Programs").join("Valkyrie"))
        .and_then(|dir| valkyrie_proto::canonical(&dir).ok());
    let dir = install_dir(exe, default_dir.as_deref())
        .context("this valk wasn't installed by install.ps1; run that again to update")?;
    let target = version_dir(dir, tag);
    std::fs::create_dir_all(&target)?;
    let installed = target.join("valk.exe");
    std::fs::rename(new, &installed)?;
    Ok(installed)
}

/// Moves a bare `<dir>\valk.exe` into its own `versions\` directory. `cmd` tries
/// `.exe` before `.cmd`, so while one sits beside `valk.cmd` it is the valk that runs
/// and the launcher is never reached. A running .exe can be renamed, not
/// deleted, so a daemon still on it keeps running.
#[cfg(any(windows, test))]
fn retire_bare(dir: &Path) -> Result<()> {
    let bare = dir.join("valk.exe");
    if !bare.is_file() {
        return Ok(());
    }
    let aside = version_dir(dir, "previous");
    std::fs::create_dir_all(&aside)?;
    std::fs::rename(&bare, aside.join("valk.exe")).with_context(|| {
        format!(
            "couldn't move {} aside, so it still runs instead of valk.cmd",
            bare.display()
        )
    })
}

/// Points `<dir>\valk.cmd` at `installed`. After the handoff, as install.ps1 does: if
/// it fails, the old launcher still runs the valk the daemon has.
#[cfg(windows)]
pub fn activate(installed: &Path) -> Result<()> {
    let version = installed.parent().context("no version directory")?;
    let dir = version
        .parent()
        .and_then(Path::parent)
        .context("no install directory")?;
    // Same length as the old one only when the tag's is (--tag can change it); a
    // shorter or longer line leaves a running cmd.exe at a stale offset.
    let relative = format!(
        r"versions\{}",
        version.file_name().unwrap_or_default().to_string_lossy()
    );
    let launcher = format!(
        "@echo off\r\nsetlocal DisableDelayedExpansion\r\n\"%~dp0{relative}\\valk.exe\" %*\r\nexit /b %errorlevel%\r\n"
    );
    let tmp = dir.join("valk.cmd.new");
    std::fs::write(&tmp, launcher)?;
    std::fs::rename(&tmp, dir.join("valk.cmd"))?;
    retire_bare(dir)
}

fn curl(args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "--proto", "=https"])
        .args(args)
        .output()
        .context("valk upgrade downloads with curl; install curl, or rerun the install script")?;
    if !out.status.success() {
        bail!(
            "couldn't fetch {}: {}",
            args.last().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod download_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_upgrade_follows_the_builds_channel() {
        assert_eq!(wanted(None, None, Channel::Stable), (None, Channel::Stable));
        assert_eq!(
            wanted(None, None, Channel::Edge),
            (Some(EDGE), Channel::Edge)
        );
    }

    #[test]
    fn edge_and_stable_switch_channels() {
        assert_eq!(
            wanted(None, Some(Channel::Edge), Channel::Stable),
            (Some(EDGE), Channel::Edge)
        );
        assert_eq!(
            wanted(None, Some(Channel::Stable), Channel::Edge),
            (None, Channel::Stable)
        );
    }

    #[test]
    fn a_tag_picks_its_own_channel() {
        assert_eq!(
            wanted(Some("v0.4.0"), None, Channel::Edge),
            (Some("v0.4.0"), Channel::Stable)
        );
        assert_eq!(
            wanted(Some("edge"), None, Channel::Stable),
            (Some(EDGE), Channel::Edge)
        );
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("valk-update-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bare_valk_exe_beside_the_launcher_is_part_of_the_install() {
        let dir = scratch("bare-launcher");
        std::fs::write(dir.join("valk.cmd"), "").unwrap();
        let exe = dir.join("valk.exe");
        assert_eq!(install_dir(&exe, None), Some(dir.as_path()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_desktops_copy_in_the_default_directory_is_part_of_the_install() {
        let dir = scratch("bare-default");
        let exe = dir.join("valk.exe");
        assert_eq!(install_dir(&exe, Some(&dir)), Some(dir.as_path()));
        // Somewhere else, with no launcher, it is somebody's own build.
        assert_eq!(install_dir(&exe, Some(&dir.join("other"))), None);
        assert_eq!(install_dir(&exe, None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_versioned_valk_belongs_to_the_directory_with_the_launcher() {
        let dir = scratch("versioned");
        std::fs::write(dir.join("valk.cmd"), "").unwrap();
        let exe = dir.join("versions").join("edge-0").join("valk.exe");
        assert_eq!(install_dir(&exe, None), Some(dir.as_path()));
        // No launcher: not an install.ps1 directory.
        std::fs::remove_file(dir.join("valk.cmd")).unwrap();
        assert_eq!(install_dir(&exe, None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn retiring_a_bare_valk_exe_moves_it_under_versions() {
        let dir = scratch("retire");
        std::fs::write(dir.join("valk.exe"), "0.5.0").unwrap();
        retire_bare(&dir).unwrap();
        assert!(!dir.join("valk.exe").exists());
        let aside: Vec<_> = std::fs::read_dir(dir.join("versions"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(
            std::fs::read_to_string(aside[0].join("valk.exe")).unwrap(),
            "0.5.0"
        );
        // Nothing bare: nothing to do.
        retire_bare(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
