//! The repositories every picker offers (backlog #240, protocol 49): one list the
//! daemon keeps, found from sessions, backlog folders and a scan of parent
//! folders, which the user can add to and hide from.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// One repository a picker offers: a main checkout's root, never a worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct KnownRepo {
    pub path: PathBuf,
    /// `~/repos/valkyrie`, as it reads.
    pub label: String,
    /// Added by hand, rather than found.
    #[serde(default)]
    pub added: bool,
}

/// A folder whose repositories (one level down) are offered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ScanFolder {
    pub path: PathBuf,
    pub label: String,
}

/// How much of Valkyrie's steering a session gets (backlog #453): what the
/// context hook and the ship policies put in front of its agent. The hooks
/// that report its state run whatever the profile: it cuts steering, not
/// observation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ContextProfile {
    /// Everything: the decisions, the backlog's instructions, per-prompt and
    /// per-file decisions, the ship and CI policies, the wrap-up nudge.
    #[default]
    Full,
    /// A short start (Valkyrie is here, never merge, the user's habits, the
    /// constraints and what they pinned, how to search for the rest) and
    /// nothing after it.
    Lean,
    /// Raw agent behaviour: nothing at start, with prompts or at a stop. The
    /// merge guard still holds.
    None,
}

impl ContextProfile {
    pub const ALL: [ContextProfile; 3] = [
        ContextProfile::Full,
        ContextProfile::Lean,
        ContextProfile::None,
    ];

    /// Its name, as the wire, `$VALK_PROFILE` and the CLI spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            ContextProfile::Full => "full",
            ContextProfile::Lean => "lean",
            ContextProfile::None => "none",
        }
    }

    pub fn parse(name: &str) -> Option<ContextProfile> {
        ContextProfile::ALL
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(name.trim()))
    }

    /// The session's own, from `$VALK_PROFILE`, which the daemon sets on every
    /// session it starts; `Full` when it's unset or unknown.
    pub fn from_env() -> ContextProfile {
        std::env::var(PROFILE_ENV)
            .ok()
            .and_then(|v| ContextProfile::parse(&v))
            .unwrap_or_default()
    }

    /// The next one, for a key that cycles through them.
    pub fn next(self) -> ContextProfile {
        let i = ContextProfile::ALL
            .iter()
            .position(|p| *p == self)
            .unwrap_or(0);
        ContextProfile::ALL[(i + 1) % ContextProfile::ALL.len()]
    }
}

/// The variable a session's profile reaches its hooks by.
pub const PROFILE_ENV: &str = "VALK_PROFILE";

/// A folder whose sessions get a profile other than `Full` unless their spawn
/// names one (backlog #453).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct FolderProfile {
    pub path: PathBuf,
    pub label: String,
    pub profile: ContextProfile,
}

/// The profile `profiles` give a session started in `dir` with none of its own:
/// the deepest folder's that holds it, else `Full`. Paths compare as spelled;
/// the daemon also resolves worktrees, which a client has no need to.
pub fn profile_for(profiles: &[FolderProfile], dir: &std::path::Path) -> ContextProfile {
    profiles
        .iter()
        .filter(|f| dir.starts_with(&f.path))
        .max_by_key(|f| f.path.components().count())
        .map_or(ContextProfile::Full, |f| f.profile)
}

/// What `Repos` replies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RepoList {
    /// Most recently worked in first.
    pub repos: Vec<KnownRepo>,
    /// The folders scanned.
    pub folders: Vec<ScanFolder>,
    /// Repositories the user hid, to offer back.
    #[serde(default)]
    pub hidden: Vec<ScanFolder>,
    /// The folders with a default profile, and theirs (backlog #453).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<FolderProfile>,
}

/// A change to the list. Paths may start with `~`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum RepoEdit {
    /// Offers this repository (a worktree adds its main checkout), and unhides it.
    Add { path: PathBuf },
    /// Stops offering this repository, however it was found.
    Hide { path: PathBuf },
    /// Offers a hidden repository again.
    Unhide { path: PathBuf },
    /// Scans this folder for repositories too.
    Scan { path: PathBuf },
    /// Stops scanning this folder, a default one included.
    Unscan { path: PathBuf },
    /// Sets the profile sessions in this folder, and the folders under it, start
    /// with when their spawn names none; `None` takes the default back off
    /// (backlog #453).
    Profile {
        path: PathBuf,
        #[serde(default)]
        profile: Option<ContextProfile>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ClientMsg;

    #[test]
    fn edits_read_as_the_web_app_writes_them() {
        let msg: ClientMsg =
            serde_json::from_str(r#"{"t":"repo_edit","req":3,"edit":{"do":"add","path":"~/x"}}"#)
                .unwrap();
        assert_eq!(
            msg,
            ClientMsg::RepoEdit {
                req: 3,
                edit: RepoEdit::Add { path: "~/x".into() },
            }
        );
        let list: RepoList =
            serde_json::from_str(r#"{"repos":[{"path":"/r/a","label":"~/a"}],"folders":[]}"#)
                .unwrap();
        assert!(!list.repos[0].added && list.hidden.is_empty() && list.profiles.is_empty());
        let msg: ClientMsg = serde_json::from_str(
            r#"{"t":"repo_edit","req":4,"edit":{"do":"profile","path":"~/a","profile":"none"}}"#,
        )
        .unwrap();
        assert_eq!(
            msg,
            ClientMsg::RepoEdit {
                req: 4,
                edit: RepoEdit::Profile {
                    path: "~/a".into(),
                    profile: Some(ContextProfile::None),
                },
            }
        );
    }

    #[test]
    fn profiles_parse_and_cycle() {
        assert_eq!(ContextProfile::parse(" Lean "), Some(ContextProfile::Lean));
        assert_eq!(ContextProfile::parse("raw"), None);
        assert_eq!(ContextProfile::None.next(), ContextProfile::Full);
        assert_eq!(
            serde_json::to_string(&ContextProfile::None).unwrap(),
            "\"none\""
        );
    }
}
