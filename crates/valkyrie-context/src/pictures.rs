//! What agents showed in their sessions (backlog #744), copied into
//! `pictures/<key>/` in the state folder: `shown.json` and the files. The key is the
//! agent's conversation, since a session's number is used again after a reboot.
//!
//! Nothing here opens a path because it was mentioned (ADR-0021 item 9): an agent
//! hands a file over, and clients read only the copy, by its id.

use crate::backlog::one_line;
use crate::shown;
use crate::work_steps::image_type;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use valkyrie_proto::{NewPicture, Picture, PictureKind};

/// Largest picture or page kept.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Shown at once, and kept for one conversation: the oldest go first.
const MAX_AT_ONCE: usize = 20;
const MAX_KEPT: usize = 50;
const MAX_LABEL: usize = 80;
const MAX_URL: usize = 500;
/// How long a conversation's pictures stay after the last one shown in it.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

/// What `shown.json` holds.
#[derive(Default, Serialize, Deserialize)]
struct Shown {
    /// The last id given.
    last: u32,
    pictures: Vec<Kept>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    #[serde(flatten)]
    picture: Picture,
    /// Its extension, by its content; empty for a link.
    #[serde(default)]
    ext: String,
}

impl Kept {
    fn file(&self) -> String {
        format!("{}.{}", self.picture.id, self.ext)
    }
}

/// The pictures of one conversation.
pub struct Pictures {
    root: PathBuf,
    dir: PathBuf,
}

impl Pictures {
    /// Those under `root` for `key`: any text, made into one plain folder name.
    pub fn at(root: &Path, key: &str) -> Pictures {
        let plain = |c: char| match c.is_ascii_alphanumeric() || c == '-' {
            true => c,
            false => '_',
        };
        let name: String = key.chars().map(plain).take(120).collect();
        Pictures {
            root: root.to_owned(),
            dir: root.join(format!("c-{name}")),
        }
    }

    fn load(&self) -> Result<Shown> {
        let path = self.dir.join("shown.json");
        match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).with_context(|| format!("read {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Shown::default()),
            Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
        }
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<Picture>> {
        let kept = self.load()?.pictures.into_iter().rev();
        Ok(kept.map(|k| k.picture).collect())
    }

    /// Where the copy of picture `id` is.
    pub fn file(&self, id: u32) -> Result<PathBuf> {
        let shown = self.load()?;
        let kept = shown.pictures.iter().find(|k| k.picture.id == id);
        let kept = kept.with_context(|| format!("no picture {id} in this session"))?;
        // The list is on disk, where anything can write: its extension too.
        if !matches!(&*kept.ext, "png" | "jpeg" | "gif" | "webp" | "html") {
            bail!("picture {id} has no file");
        }
        Ok(self.dir.join(kept.file()))
    }

    /// Copies `new` in, all or none, and returns the list. The caller holds a lock
    /// over it.
    pub fn show(&self, new: &[NewPicture], now: u64) -> Result<Vec<Picture>> {
        if new.is_empty() {
            bail!("give a picture, an .html file or a link to show");
        }
        if new.len() > MAX_AT_ONCE {
            bail!("at most {MAX_AT_ONCE} at once");
        }
        // Every one read before any is written.
        let read = new.iter().map(take).collect::<Result<Vec<_>>>()?;
        valkyrie_proto::ensure_private_dir(&self.root)?;
        prune(&self.root);
        // After pruning, which may have taken this conversation's own.
        let mut shown = self.load()?;
        valkyrie_proto::ensure_private_dir(&self.dir)?;
        for (mut kept, bytes) in read {
            shown.last += 1;
            kept.picture.id = shown.last;
            kept.picture.at = now;
            if let Some(bytes) = bytes {
                self.write(&kept.file(), &bytes)?;
            }
            shown.pictures.push(kept);
        }
        let over = shown.pictures.len().saturating_sub(MAX_KEPT);
        let gone: Vec<Kept> = shown.pictures.drain(..over).collect();
        self.write("shown.json", &serde_json::to_vec(&shown)?)?;
        for old in gone.iter().filter(|k| !k.ext.is_empty()) {
            let _ = std::fs::remove_file(self.dir.join(old.file()));
        }
        self.list()
    }

    /// Whole or not at all: beside it, then in its place.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let (path, part) = (self.dir.join(name), self.dir.join(format!("{name}.part")));
        let mut options = valkyrie_proto::private_file();
        let mut write = || -> std::io::Result<()> {
            let mut file = options
                .write(true)
                .create(true)
                .truncate(true)
                .open(&part)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            std::fs::rename(&part, &path)
        };
        write().with_context(|| format!("write {}", path.display()))
    }
}

/// What `new` names, read and checked; its bytes, unless it's a link.
fn take(new: &NewPicture) -> Result<(Kept, Option<Vec<u8>>)> {
    let what = new.what.trim();
    let named = |own: &str| {
        let label = one_line(&shown(&new.label, false));
        let label = match label.trim() {
            "" => one_line(&shown(own, false)),
            given => given.to_owned(),
        };
        label.chars().take(MAX_LABEL).collect::<String>()
    };
    if what.starts_with("https://") || what.starts_with("http://") {
        let plain = shown(what, false) == what && !what.contains(char::is_whitespace);
        if !plain || what.chars().count() > MAX_URL {
            bail!("that isn't a plain link of at most {MAX_URL} characters");
        }
        let picture = Picture {
            kind: PictureKind::Link,
            label: named(what),
            url: what.to_owned(),
            ..Default::default()
        };
        let ext = String::new();
        return Ok((Kept { picture, ext }, None));
    }
    let path = Path::new(what);
    if !path.is_absolute() {
        bail!("{what}: give its absolute path");
    }
    // Before it's opened: opening a pipe would wait for its writer.
    let meta = std::fs::metadata(path).with_context(|| format!("can't read {what}"))?;
    if !meta.is_file() {
        bail!("{what} isn't a file");
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).with_context(|| format!("can't read {what}"))?;
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!("{what} is over {} MB", MAX_BYTES >> 20);
    }
    let html = path.extension().and_then(|e| e.to_str());
    let html = html.is_some_and(|e| ["html", "htm"].iter().any(|h| e.eq_ignore_ascii_case(h)));
    let (kind, ext) = match image_type(&bytes) {
        Some(ext) => (PictureKind::Picture, ext),
        None if html && std::str::from_utf8(&bytes).is_ok() => (PictureKind::Page, "html"),
        None => bail!("{what} isn't a png, jpeg, webp, gif or .html file"),
    };
    let own = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let picture = Picture {
        kind,
        label: named(&own.unwrap_or_default()),
        ..Default::default()
    };
    let ext = ext.to_owned();
    Ok((Kept { picture, ext }, Some(bytes)))
}

/// Removes the conversations nothing was shown in for `KEEP`.
fn prune(root: &Path) {
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with("c-");
        let list = std::fs::metadata(entry.path().join("shown.json"));
        let at = list.and_then(|m| m.modified());
        let old = at.is_ok_and(|t| t.elapsed().is_ok_and(|age| age > KEEP));
        if ours && old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let name = format!("valk-pictures-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
        fn put(&self, name: &str, bytes: &[u8]) -> NewPicture {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            NewPicture {
                what: path.to_str().unwrap().into(),
                label: String::new(),
            }
        }
        fn of(&self, key: &str) -> Pictures {
            Pictures::at(&self.0.join("pictures"), key)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_picture_outlives_the_file_it_came_from() {
        let dir = Dir::new("outlives");
        let mut shot = dir.put("shot.png", PNG);
        let page = dir.put("flow.html", b"<button>Next</button>");
        shot.label = "after\nthe fix".into();
        let link = NewPicture {
            what: "https://claude.ai/artifact/x".into(),
            label: "Published".into(),
        };
        let p = dir.of("conversation");
        let list = p.show(&[shot.clone(), page, link], 7).unwrap();
        std::fs::remove_file(&shot.what).unwrap();
        let says: Vec<_> = list.iter().map(|p| (p.id, p.kind, &*p.label)).collect();
        assert_eq!(
            says,
            [
                (3, PictureKind::Link, "Published"),
                (2, PictureKind::Page, "flow.html"),
                (1, PictureKind::Picture, "after the fix"),
            ]
        );
        assert_eq!(std::fs::read(p.file(1).unwrap()).unwrap(), PNG);
        assert!(p.file(3).is_err(), "a link has no file");
        assert!(p.file(9).is_err());
        assert!(dir.of("another").list().unwrap().is_empty());
    }

    #[test]
    fn one_that_cant_be_shown_leaves_nothing() {
        let dir = Dir::new("refused");
        let good = dir.put("shot.png", PNG);
        let p = dir.of("c");
        for bad in [
            dir.put("draw.svg", b"<svg onload='x()'/>"),
            dir.put("notes.txt", b"words"),
            dir.put("fake.png", b"<script>"),
            dir.put("bad.html", b"\xff\xfe\x00"),
            dir.put("big.png", &[PNG, &vec![0; MAX_BYTES as usize]].concat()),
            NewPicture {
                what: "shot.png".into(),
                ..Default::default()
            },
            NewPicture {
                what: dir.0.to_str().unwrap().into(),
                ..Default::default()
            },
            NewPicture {
                what: "https://a.b/ c".into(),
                ..Default::default()
            },
            NewPicture {
                what: "javascript:x()".into(),
                ..Default::default()
            },
        ] {
            assert!(p.show(&[good.clone(), bad.clone()], 1).is_err(), "{bad:?}");
        }
        assert!(p.list().unwrap().is_empty());
    }

    #[test]
    fn the_oldest_go_and_their_ids_are_not_used_again() {
        let dir = Dir::new("oldest");
        let shot = dir.put("shot.png", PNG);
        let p = dir.of("c");
        let first = p.show(std::slice::from_ref(&shot), 1).unwrap()[0].id;
        let gone = p.file(first).unwrap();
        for _ in 0..3 {
            p.show(&vec![shot.clone(); MAX_AT_ONCE], 1).unwrap();
        }
        let list = p.list().unwrap();
        assert_eq!((list.len(), list[0].id), (MAX_KEPT, 61));
        assert!(!gone.exists() && p.file(first).is_err());
    }

    #[test]
    fn a_key_is_one_folder_under_the_root() {
        let root = Path::new("/s/pictures");
        for key in ["../../etc", "/etc/passwd", "a/../b", "..", ""] {
            let dir = Pictures::at(root, key).dir;
            assert_eq!(dir.parent(), Some(root), "{key}");
            assert!(dir.file_name().is_some(), "{key}");
        }
    }
}
