//! Folders for the new-session launcher (DESIGN §8.8): where sessions already run,
//! and a listing to browse into any folder. The repositories it offers are the
//! daemon's one list (backlog #240). Only directories are listed, never files.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Entries in one listing.
const MAX_LIST: usize = 400;

#[derive(Debug, Serialize, PartialEq)]
pub struct Place {
    pub path: String,
    /// `~/repos/valkyrie`, as it reads.
    pub label: String,
    pub git: bool,
    /// For a folder in a linked worktree, its repository's main checkout, whose
    /// steering profile the daemon gives it (backlog #474).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
    /// With `main`, that worktree's own root: a profile set there or below beats
    /// the main checkout's (backlog #515).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Places {
    pub home: String,
    /// The shell a shell session runs.
    pub shell: String,
    /// Where sessions run now, most recent first.
    pub recent: Vec<Place>,
}

pub fn home() -> PathBuf {
    valkyrie_proto::home_dir()
}

pub fn shell() -> String {
    valkyrie_proto::default_shell()
}

pub fn place(path: &Path, home: &Path) -> Place {
    let (main, worktree) = linked(path);
    Place {
        path: path.to_string_lossy().into_owned(),
        label: label(path, home),
        git: valkyrie_context::project::is_checkout(path),
        main,
        worktree,
    }
}

/// `Place::main` and `Place::worktree`.
fn linked(path: &Path) -> (Option<String>, Option<String>) {
    let text = |p: PathBuf| p.to_string_lossy().into_owned();
    valkyrie_context::repos::linked(path)
        .map(|l| (text(l.main), text(l.worktree)))
        .unzip()
}

fn label(path: &Path, home: &Path) -> String {
    valkyrie_context::repos::label(path, home)
}

fn hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with('.'))
}

#[derive(Debug, Serialize)]
pub struct Listing {
    pub path: String,
    pub label: String,
    pub parent: Option<String>,
    pub git: bool,
    /// As `Place::main`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main: Option<String>,
    /// As `Place::worktree`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    pub dirs: Vec<Place>,
}

/// The folders in `path` (`~` and `~/…` allowed), hidden ones last.
pub fn list(path: &str, home: &Path) -> std::io::Result<Listing> {
    let path = valkyrie_proto::canonical(&expand(path, home))?;
    let home = &valkyrie_proto::canonical(home).unwrap_or_else(|_| home.to_path_buf());
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&path)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort_by_key(|p| {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        (hidden(p), name)
    });
    dirs.truncate(MAX_LIST);
    let (main, worktree) = linked(&path);
    Ok(Listing {
        label: label(&path, home),
        parent: path.parent().map(|p| p.to_string_lossy().into_owned()),
        git: valkyrie_context::project::is_checkout(&path),
        main,
        worktree,
        dirs: dirs.iter().map(|d| place(d, home)).collect(),
        path: path.to_string_lossy().into_owned(),
    })
}

pub fn expand(path: &str, home: &Path) -> PathBuf {
    let path = path.trim();
    if path == "~" || path.is_empty() {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders() {
        let home = std::env::temp_dir().join(format!("valk-places-{}", std::process::id()));
        for dir in [
            "repos/a/.git",
            "repos/b/.git",
            "repos/plain",
            "repos/.hidden/.git",
            "code/c/.git",
        ] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        std::fs::write(home.join("repos/a.txt"), "").unwrap();
        // A real repository has a HEAD; a stray empty `.git` is not one.
        for repo in ["repos/a", "repos/b", "repos/.hidden", "code/c"] {
            std::fs::write(home.join(repo).join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        }
        std::fs::create_dir_all(home.join("repos/stray/.git")).unwrap();
        // A linked worktree of `a`.
        let private = home.join("repos/a/.git/worktrees/x");
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(private.join("commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(home.join("trees/x/src")).unwrap();
        let pointer = format!("gitdir: {}\n", private.display());
        std::fs::write(home.join("trees/x/.git"), pointer).unwrap();

        let listing = list("~/repos", &home).unwrap();
        assert_eq!(listing.label, "~/repos");
        let names: Vec<&str> = listing.dirs.iter().map(|d| d.label.as_str()).collect();
        assert_eq!(
            names,
            [
                "~/repos/a",
                "~/repos/b",
                "~/repos/plain",
                "~/repos/stray",
                "~/repos/.hidden"
            ]
        );
        assert!(listing.dirs[0].git && !listing.dirs[2].git && !listing.dirs[3].git);
        assert_eq!((&listing.main, &listing.worktree), (&None, &None));
        // A folder in a worktree says where that starts, and its main checkout.
        let real = valkyrie_proto::canonical(&home).unwrap();
        // Joined a part at a time, for Windows' separators.
        let at = |p: &str| {
            let path = p.split('/').fold(real.clone(), |at, part| at.join(part));
            Some(path.to_string_lossy().into_owned())
        };
        let tree = list("~/trees/x", &home).unwrap();
        for (main, worktree) in [
            (&tree.main, &tree.worktree),
            (&tree.dirs[0].main, &tree.dirs[0].worktree),
        ] {
            assert_eq!((main, worktree), (&at("repos/a"), &at("trees/x")));
        }
        assert!(list("~/nope", &home).is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
