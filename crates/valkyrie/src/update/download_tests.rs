//! Updating over a fake GitHub: what's asked for, what's refused, and that a
//! refused download leaves the installed valk as it was.

use super::*;
use std::cell::RefCell;

const OURS: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";
const OLD_BINARY: &str = "the installed valk";

/// A directory with an installed `valk` in it, gone with the test.
struct Installed(PathBuf);

impl Installed {
    fn new(test: &str) -> Installed {
        let dir = std::env::temp_dir().join(format!("valk-download-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("valk"), OLD_BINARY).unwrap();
        Installed(dir)
    }
    fn exe(&self) -> PathBuf {
        self.0.join("valk")
    }
    /// The old binary is in place and nothing is left beside it.
    #[track_caller]
    fn is_untouched(&self) {
        assert_eq!(std::fs::read_to_string(self.exe()).unwrap(), OLD_BINARY);
        self.has_only_valk();
    }
    #[track_caller]
    fn has_only_valk(&self) {
        let names: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["valk"], "the download left files behind");
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What GitHub answers, and what it was asked.
struct GitHub {
    latest: String,
    commit: String,
    archive: Vec<u8>,
    /// The published checksum; `None`: the archive's own.
    sum: Option<String>,
    down: bool,
    asked: RefCell<Vec<String>>,
}

impl GitHub {
    fn with(archive: Vec<u8>) -> GitHub {
        GitHub {
            latest: r#"{"tag_name":"v9.0.0"}"#.into(),
            commit: format!("{NEW}\n"),
            archive,
            sum: None,
            down: false,
            asked: RefCell::default(),
        }
    }
    fn get(&self, args: &[&str]) -> Result<Vec<u8>> {
        let url = *args.last().unwrap();
        self.asked.borrow_mut().push(url.to_owned());
        ensure!(!self.down, "couldn't fetch {url}");
        if url.ends_with("/releases/latest") {
            return Ok(self.latest.clone().into_bytes());
        }
        if url.contains("/commits/") {
            return Ok(self.commit.clone().into_bytes());
        }
        if url.ends_with(".sha256") {
            let own = || {
                let digest = Sha256::digest(&self.archive);
                digest.iter().map(|b| format!("{b:02x}")).collect()
            };
            let sum = self.sum.clone().unwrap_or_else(own);
            return Ok(format!("{sum}  valk.tar.gz\n").into_bytes());
        }
        ensure!(args[0] == "-o", "unexpected request: {args:?}");
        std::fs::write(args[1], &self.archive)?;
        Ok(Vec::new())
    }
    fn asked(&self, what: &str) -> bool {
        self.asked.borrow().iter().any(|url| url.contains(what))
    }
}

/// Runs `f` as the build of `OURS` on `channel`, installed at `at`.
fn as_build<T>(at: &Installed, hub: &GitHub, channel: Channel, f: impl FnOnce(&Build) -> T) -> T {
    f(&Build {
        commit: OURS,
        channel,
        get: &|args| hub.get(args),
        exe: &|| Ok(at.exe()),
    })
}

#[cfg(unix)]
mod installing {
    use super::*;

    /// A release archive holding one file, `name`.
    fn archive(at: &Installed, name: &str, text: &str) -> Vec<u8> {
        let dir = at.0.with_extension("release");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
        let out = Command::new("tar")
            .args(["-czf", "-", "-C"])
            .arg(&dir)
            .arg(name)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    }

    /// A valk that says it's `version`.
    fn valk(at: &Installed, version: &str) -> Vec<u8> {
        archive(at, "valk", &format!("#!/bin/sh\necho 'valk {version}'\n"))
    }

    #[test]
    fn a_new_release_takes_the_binarys_place() {
        let at = Installed::new("new");
        let hub = GitHub::with(valk(&at, "9.0.0 (2222222)"));
        let next = as_build(&at, &hub, Channel::Stable, |b| {
            update_build(b, false, None, None)
        });
        assert_eq!(next.unwrap(), Next::Handoff(Some(at.exe())));
        assert_eq!(version_of(&at.exe()).unwrap(), "9.0.0 (2222222)");
        at.has_only_valk();
        assert!(hub.asked("/releases/download/v9.0.0/valk-"));
    }

    #[test]
    fn a_wrong_checksum_changes_nothing() {
        let at = Installed::new("checksum");
        let mut hub = GitHub::with(valk(&at, "9.0.0"));
        // An empty checksum file is no pass either.
        for sum in ["0".repeat(64), String::new()] {
            hub.sum = Some(sum);
            let err = as_build(&at, &hub, Channel::Stable, |b| {
                update_build(b, false, None, None)
            })
            .unwrap_err();
            assert!(err.to_string().contains("checksum mismatch"), "{err:#}");
            at.is_untouched();
        }
    }

    #[test]
    fn a_checksum_in_capitals_is_the_same_checksum() {
        let at = Installed::new("capitals");
        let mut hub = GitHub::with(valk(&at, "9.0.0"));
        let digest = Sha256::digest(&hub.archive);
        hub.sum = Some(digest.iter().map(|b| format!("{b:02X}")).collect());
        let next = as_build(&at, &hub, Channel::Stable, |b| {
            update_build(b, false, None, None)
        });
        assert_eq!(next.unwrap(), Next::Handoff(Some(at.exe())));
    }

    #[test]
    fn a_download_that_isnt_a_working_valk_changes_nothing() {
        let at = Installed::new("broken");
        for (bytes, why) in [
            (b"not an archive".to_vec(), "couldn't unpack"),
            (archive(&at, "README", "hello"), "has no valk in it"),
            (
                archive(&at, "valk", "#!/bin/sh\nexit 1\n"),
                "doesn't run here",
            ),
        ] {
            let hub = GitHub::with(bytes);
            let err = as_build(&at, &hub, Channel::Stable, |b| {
                update_build(b, false, None, None)
            })
            .unwrap_err();
            assert!(err.to_string().contains(why), "{err:#}");
            at.is_untouched();
        }
    }

    #[test]
    fn a_release_still_serving_this_build_is_left_for_later() {
        let at = Installed::new("same");
        let hub = GitHub::with(valk(&at, VERSION));
        as_build(&at, &hub, Channel::Edge, |b| {
            assert_eq!(update_build(b, false, None, None).unwrap(), Next::Stop);
            assert_eq!(follow_build(b, None).unwrap(), Edge::NotUp(NEW.into()));
        });
        at.is_untouched();
    }

    #[test]
    fn following_edge_installs_its_new_build() {
        let at = Installed::new("follow");
        let hub = GitHub::with(valk(&at, "9.0.0-edge"));
        let found = as_build(&at, &hub, Channel::Edge, |b| follow_build(b, Some(OURS)));
        assert_eq!(
            found.unwrap(),
            Edge::Ready {
                exe: at.exe(),
                commit: NEW.into(),
                tag: EDGE.into(),
            }
        );
        assert!(hub.asked("/releases/download/edge/valk-"));
        assert!(!hub.asked("/releases/latest"));
    }

    #[test]
    fn a_directory_it_cant_write_says_so() {
        let at = Installed::new("unwritable");
        let hub = GitHub::with(valk(&at, "9.0.0"));
        // The binary's directory is a file, which fails for root too.
        let build = Build {
            commit: OURS,
            channel: Channel::Stable,
            get: &|args| hub.get(args),
            exe: &|| Ok(at.exe().join("valk")),
        };
        let err = update_build(&build, false, None, None).unwrap_err();
        assert!(err.to_string().contains("can't write beside"), "{err:#}");
        assert!(!hub.asked("/releases/download/"));
        at.is_untouched();
    }
}

#[test]
fn checking_only_reports() {
    let at = Installed::new("check");
    let hub = GitHub::with(Vec::new());
    for (tag, channel) in [
        (None, None),
        (Some("v0.4.0"), None),
        (None, Some(Channel::Edge)),
    ] {
        let next = as_build(&at, &hub, Channel::Stable, |b| {
            update_build(b, true, tag, channel)
        });
        assert_eq!(next.unwrap(), Next::Stop);
    }
    let next = as_build(&at, &hub, Channel::Edge, |b| {
        update_build(b, true, None, Some(Channel::Stable))
    });
    assert_eq!(next.unwrap(), Next::Stop);
    assert!(!hub.asked("/releases/download/"));
    at.is_untouched();
}

#[test]
fn the_release_already_running_isnt_downloaded_again() {
    let at = Installed::new("current");
    let mut hub = GitHub::with(Vec::new());
    hub.commit = OURS.into();
    as_build(&at, &hub, Channel::Stable, |b| {
        assert_eq!(update_build(b, false, None, None).unwrap(), Next::Current);
        assert_eq!(follow_build(b, None).unwrap(), Edge::Current(OURS.into()));
        assert_eq!(newer_than(b, &at.0), None);
    });
    assert!(!hub.asked("/releases/download/"));
}

#[test]
fn switching_channel_downloads_even_the_same_commit() {
    let at = Installed::new("switch");
    let mut hub = GitHub::with(b"not an archive".to_vec());
    hub.commit = OURS.into();
    let next = as_build(&at, &hub, Channel::Stable, |b| {
        update_build(b, false, None, Some(Channel::Edge))
    });
    assert!(next.is_err());
    assert!(hub.asked("/releases/download/edge/"));
}

#[test]
fn a_build_the_daemon_refused_isnt_tried_again() {
    let at = Installed::new("refused");
    let hub = GitHub::with(Vec::new());
    let found = as_build(&at, &hub, Channel::Edge, |b| follow_build(b, Some(NEW)));
    assert_eq!(found.unwrap(), Edge::Failed(NEW.into()));
    assert!(!hub.asked("/releases/download/"));
}

#[test]
fn a_tag_that_could_change_the_url_is_never_asked_for() {
    let hub = GitHub::with(Vec::new());
    for tag in ["main", "v1/../../other", "v1?x=1", "v1 2", "", "0.4.0"] {
        let err = find(&|args| hub.get(args), Some(tag)).unwrap_err();
        assert!(err.to_string().contains("isn't a release tag"), "{err:#}");
    }
    assert!(hub.asked.borrow().is_empty());
}

#[test]
fn odd_answers_from_github_are_errors() {
    let mut hub = GitHub::with(Vec::new());
    let said = |hub: &GitHub, tag| format!("{:#}", find(&|args| hub.get(args), tag).unwrap_err());
    for commit in ["", "2222222", &"z".repeat(40)] {
        hub.commit = commit.into();
        assert!(said(&hub, None).contains("GitHub gave no commit for v9.0.0"));
    }
    hub.latest = "<html>".into();
    assert!(said(&hub, None).contains("reading GitHub's release info"));
    hub.latest = "{}".into();
    assert!(said(&hub, None).contains("GitHub named no latest release"));
    hub.down = true;
    assert!(said(&hub, None).contains("couldn't fetch"));
    assert!(said(&hub, Some("v0.0.9")).contains("there is no release v0.0.9"));
    assert!(said(&hub, Some(EDGE)).contains("there is no edge release yet"));
}

#[test]
fn the_notice_asks_github_once_a_day_per_channel() {
    let at = Installed::new("notice");
    let hub = GitHub::with(Vec::new());
    let look = |channel| as_build(&at, &hub, channel, |b| newer_than(b, &at.0));
    let asks = || hub.asked.borrow().len();

    assert_eq!(look(Channel::Stable).as_deref(), Some("v9.0.0 (2222222)"));
    let once = asks();
    assert_eq!(look(Channel::Stable).as_deref(), Some("v9.0.0 (2222222)"));
    assert_eq!(asks(), once, "the kept answer was not used");
    // Edge keeps its own answer.
    assert_eq!(look(Channel::Edge).as_deref(), Some("edge (2222222)"));
    assert!(asks() > once);

    // A day old, or not what we wrote: asked again.
    for kept in [format!("1000 {NEW} v8.0.0\n"), "garbage".into()] {
        std::fs::write(at.0.join("update-check"), kept).unwrap();
        let before = asks();
        assert_eq!(look(Channel::Stable).as_deref(), Some("v9.0.0 (2222222)"));
        assert!(asks() > before);
    }
}

#[test]
fn the_notice_is_silent_when_github_is_down() {
    let at = Installed::new("down");
    let mut hub = GitHub::with(Vec::new());
    hub.down = true;
    let said = as_build(&at, &hub, Channel::Stable, |b| newer_than(b, &at.0));
    assert_eq!(said, None);
    // Nothing kept, so the next look asks again.
    assert!(!at.0.join("update-check").exists());
}

/// Tests are always a build from source.
#[test]
fn a_build_from_source_downloads_nothing() {
    assert_eq!(update(false, None, None).unwrap(), Next::Handoff(None));
    for (check, tag, channel) in [
        (true, None, None),
        (false, Some("v0.4.0"), None),
        (false, None, Some(Channel::Edge)),
    ] {
        let err = update(check, tag, channel).unwrap_err();
        assert!(err.to_string().contains("built from source"), "{err:#}");
    }
    assert!(follow_channel(None).is_err());
    assert_eq!(newer_release(), None);
}

#[test]
fn curl_refuses_anything_but_https() {
    let err = curl(&["http://127.0.0.1:9/valk"]).unwrap_err();
    let said = err.to_string();
    assert!(
        said.contains("couldn't fetch http://127.0.0.1:9/valk"),
        "{said}"
    );
    // Refused by the scheme, not because nothing listens there.
    assert!(said.to_lowercase().contains("protocol"), "{said}");
}
