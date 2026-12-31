//! Move to a project (backlog #497), as on the web: `m` on a live chat opens a
//! real dialog (rules 8 and 9) that dims the page and owns the footer. Pick
//! the repo, read the summary the chat's own agent wrote (`e` opens it in your
//! editor), and ↩ starts the repo's agent there on it, with the chat as its
//! origin. The repo's own agent and steering apply; `a` and `s` change them,
//! `t` takes the whole chat along as a file or not. The chat keeps running.

use crate::compose::{AGENTS, last_launch};
use crate::theme::Theme;
use crate::{fit, next_key};
use ratatui::layout::Rect;
use ratatui::style::{self, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use std::path::{Path, PathBuf};
use valkyrie_proto::{ChatMoveTo, ContextProfile, FolderProfile, Item, SessionId, Size};

/// What a key in the dialog asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Do {
    Cancel,
    Say(String),
    /// Open the summary in your editor.
    Edit(String),
    Start(SessionId, ChatMoveTo),
}

/// The agents a move can start: every one but a shell.
fn agents() -> impl Iterator<Item = (usize, (&'static str, &'static str))> {
    AGENTS
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, (a, _))| *a != "shell")
}

#[derive(Debug)]
pub(crate) struct Dialog {
    pub(crate) chat: SessionId,
    pub(crate) name: String,
    repos: Vec<PathBuf>,
    cursor: usize,
    /// The summary; `None` while the chat's agent writes it.
    pub(crate) summary: Option<String>,
    /// Why the summary is the chat's last reply.
    fallback: Option<String>,
    /// Why there's no summary at all.
    failed: Option<String>,
    /// Into `AGENTS`; `None`: what the repo last ran.
    agent: Option<usize>,
    /// `None`: the folder's own.
    profile: Option<ContextProfile>,
    transcript: bool,
    pub(crate) starting: bool,
    error: Option<String>,
    /// The summary on its way from the daemon.
    pub(crate) draft: Option<Draft>,
}

/// What `DraftMove` answers, as it arrives.
pub(crate) type Draft = tokio::sync::oneshot::Receiver<Result<(String, Option<String>), String>>;

impl Dialog {
    pub(crate) fn new(chat: SessionId, name: String, repos: Vec<PathBuf>) -> Self {
        Self {
            chat,
            name,
            repos,
            cursor: 0,
            summary: None,
            fallback: None,
            failed: None,
            agent: None,
            profile: None,
            transcript: true,
            starting: false,
            error: None,
            draft: None,
        }
    }

    /// Takes the summary, if it came.
    pub(crate) fn poll(&mut self) {
        let Some(rx) = &mut self.draft else { return };
        match rx.try_recv() {
            Ok(got) => {
                self.draft = None;
                self.drafted(got);
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            Err(_) => {
                self.draft = None;
                self.drafted(Err("the daemon didn't answer".into()));
            }
        }
    }

    /// The chat's agent wrote the summary, or the daemon fell back to its
    /// last reply.
    pub(crate) fn drafted(&mut self, got: Result<(String, Option<String>), String>) {
        match got {
            Ok((summary, fallback)) => {
                self.summary.get_or_insert(summary);
                self.fallback = fallback;
            }
            Err(e) => {
                self.summary.get_or_insert_with(String::new);
                self.failed = Some(e);
            }
        }
    }

    /// What you wrote in your editor.
    pub(crate) fn edited(&mut self, text: String) {
        self.summary = Some(text.trim().to_owned());
        self.error = None;
    }

    /// The daemon refused the move: say why, and stay open.
    pub(crate) fn refused(&mut self, why: String) {
        self.starting = false;
        self.error = Some(why);
    }

    fn repo(&self) -> Option<&Path> {
        self.repos.get(self.cursor).map(PathBuf::as_path)
    }

    fn ran(&self, items: &[Item]) -> (&'static str, &'static str) {
        match self.agent {
            Some(i) => AGENTS[i],
            None => last_launch(self.repo(), items),
        }
    }

    fn steering(&self, profiles: &[FolderProfile]) -> ContextProfile {
        self.profile.unwrap_or_else(|| match self.repo() {
            Some(r) => valkyrie_proto::repos::profile_for(profiles, r),
            None => ContextProfile::Full,
        })
    }

    pub(crate) fn keys(
        &mut self,
        mut bytes: &[u8],
        items: &[Item],
        profiles: &[FolderProfile],
        size: Size,
    ) -> Vec<Do> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            let n = self.repos.len();
            match key {
                b"k" | b"\x1b[A" | b"\x1bOA" => {
                    self.cursor = self.cursor.saturating_sub(1);
                    self.agent = None;
                    self.profile = None;
                }
                b"j" | b"\x1b[B" | b"\x1bOB" => {
                    self.cursor = (self.cursor + 1).min(n.saturating_sub(1));
                    self.agent = None;
                    self.profile = None;
                }
                b"a" => {
                    let (agent, model) = self.ran(items);
                    let list: Vec<usize> = agents().map(|(i, _)| i).collect();
                    let at = list
                        .iter()
                        .position(|&i| AGENTS[i] == (agent, model))
                        .map_or(0, |p| (p + 1) % list.len());
                    self.agent = Some(list[at]);
                }
                b"s" => self.profile = Some(self.steering(profiles).next()),
                b"t" => self.transcript = !self.transcript,
                b"e" => match &self.summary {
                    Some(s) => out.push(Do::Edit(s.clone())),
                    None => out.push(Do::Say("the summary is still being written".into())),
                },
                b"\r" | b"\n" if !self.starting => {
                    let Some(repo) = self.repo().map(Path::to_path_buf) else {
                        out.push(Do::Say("no repos yet: add one from a new session".into()));
                        continue;
                    };
                    let summary = match &self.summary {
                        None => {
                            out.push(Do::Say("the summary is still being written".into()));
                            continue;
                        }
                        Some(s) if s.trim().is_empty() => {
                            out.push(Do::Say("the summary is empty: e writes one".into()));
                            continue;
                        }
                        Some(s) => s.clone(),
                    };
                    let (agent, model) = self.ran(items);
                    self.starting = true;
                    out.push(Do::Start(
                        self.chat,
                        ChatMoveTo {
                            cwd: repo,
                            agent: agent.to_owned(),
                            model: model.to_owned(),
                            profile: self.profile,
                            summary,
                            transcript: self.transcript,
                            size,
                        },
                    ));
                }
                b"q" | [0x03] => out.push(Do::Cancel),
                b"\x1b" if whole => out.push(Do::Cancel),
                _ => {}
            }
        }
        out
    }

    pub(crate) fn draw(
        &self,
        frame: &mut ratatui::Frame,
        over: Rect,
        items: &[Item],
        profiles: &[FolderProfile],
        t: &Theme,
    ) {
        crate::dim(frame, over, t);
        let width = over.width.saturating_sub(4).min(84);
        let height = over.height.saturating_sub(2).min(26);
        let rect = Rect::new(
            over.x + over.width.saturating_sub(width) / 2,
            over.y + over.height.saturating_sub(height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, rect);
        let keys = crate::keysheet::Keys::dialog("Move this chat")
            .key("↩", "start")
            .key("a", "change the agent")
            .key("s", "change the steering")
            .key("t", "the transcript, with it or not")
            .key("e", "edit the summary")
            .key("j k", "pick the repo")
            .key("esc", "cancel");
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(style::Style::new().fg(t.accent))
            .title(
                format!(" Move '{}' to a project ", fit(&self.name, 40))
                    .fg(t.fg)
                    .bold(),
            )
            .style(style::Style::new().bg(t.panel).fg(t.fg));
        let block = crate::keysheet::on_border(block, &keys, rect, t);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let w = inner.width as usize;

        let mut lines = vec![Line::from(" Repo".fg(t.dim()).bold())];
        let room = 5usize;
        let skip = (self.cursor + 1).saturating_sub(room);
        if self.repos.is_empty() {
            lines.push(
                "   No repos yet: add one from a new session."
                    .fg(t.muted)
                    .into(),
            );
        }
        for (i, r) in self.repos.iter().enumerate().skip(skip).take(room) {
            let here = i == self.cursor;
            let name = r.file_name().map_or_else(
                || r.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let line = format!(" {} {name}   {}", if here { "›" } else { " " }, tilde(r));
            let line = fit(&line, w);
            lines.push(if here {
                Line::from(line.fg(t.fg).bold())
            } else {
                Line::from(line.fg(t.secondary()))
            });
        }
        lines.push(Line::default());
        lines.push(Line::from(" Summary it starts on".fg(t.dim()).bold()));
        let rows = inner.height.saturating_sub(lines.len() as u16 + 5) as usize;
        match &self.summary {
            None => lines.push("   the chat's agent is writing it…".fg(t.muted).into()),
            Some(s) => {
                let wrapped = crate::comments::wrap(s, w.saturating_sub(4));
                let more = wrapped.len() > rows;
                for row in wrapped.iter().take(rows.saturating_sub(more as usize)) {
                    lines.push(Line::from(format!("   {row}").fg(t.fg)));
                }
                if more {
                    lines.push("   … e opens all of it".fg(t.muted).into());
                }
            }
        }
        if let Some(why) = &self.failed {
            lines.push(Line::from(
                fit(&format!("   No summary ({why}): e writes one."), w).fg(t.muted),
            ));
        } else if let Some(why) = &self.fallback {
            lines.push(Line::from(
                fit(
                    &format!(
                        "   Its own agent couldn't write one ({why}): this is its last reply."
                    ),
                    w,
                )
                .fg(t.muted),
            ));
        }
        lines.push(Line::default());
        let (agent, model) = self.ran(items);
        let ran = if model.is_empty() {
            agent.to_owned()
        } else {
            format!("{agent} {model}")
        };
        let steering = match self.steering(profiles) {
            ContextProfile::Full => "full",
            ContextProfile::Lean => "lean",
            ContextProfile::None => "none",
        };
        lines.push(Line::from(vec![
            format!(" {ran}").fg(t.secondary()),
            " · ".fg(t.muted),
            format!("{steering} steering").fg(t.secondary()),
            " (s)".fg(t.muted),
            " · ".fg(t.muted),
            format!(
                "whole chat as a file: {}",
                if self.transcript { "on" } else { "off" }
            )
            .fg(t.secondary()),
            " (t)".fg(t.muted),
        ]));
        let foot = match (&self.error, self.starting) {
            (Some(e), _) => fit(&format!(" Couldn't move it: {e}"), w).fg(t.blocked),
            (None, true) => " starting…".fg(t.muted),
            (None, false) => " The chat keeps running.".fg(t.muted),
        };
        lines.push(Line::from(foot));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// "moved to valkyrie · session 14", on a chat that moved (backlog #497);
/// "moved to valkyrie" once that session is gone (session 0, #505: no live
/// session has id 0).
pub(crate) fn moved_line(m: &valkyrie_proto::Moved) -> String {
    let repo = m.cwd.file_name().map_or_else(
        || m.cwd.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    match m.session {
        0 => format!("moved to {repo}"),
        id => format!("moved to {repo} · session {id}"),
    }
}

/// "from chat 'trip plans'", on a session moved out of one, while that chat
/// still names it (backlog #497).
pub(crate) fn from_line(
    s: &valkyrie_proto::SessionInfo,
    sessions: &[valkyrie_proto::SessionInfo],
) -> Option<String> {
    let o = s.origin.as_ref()?;
    let linked = sessions.iter().any(|c| {
        c.id == o.session && c.kind.is_chat() && c.moved_to.iter().any(|m| m.session == s.id)
    });
    let name = if o.name.is_empty() { "a chat" } else { &o.name };
    Some(match linked {
        true => format!("from chat '{name}' (#{})", o.session),
        false => format!("from chat '{name}'"),
    })
}

/// `~/repos/x` for a folder under home.
fn tilde(p: &Path) -> String {
    let home = valkyrie_proto::home_dir();
    match p.strip_prefix(&home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size() -> Size {
        Size { cols: 80, rows: 24 }
    }

    #[test]
    fn it_starts_on_the_picked_repo_once_the_summary_is_in() {
        let mut d = Dialog::new(4, "trip".into(), vec!["/r/a".into(), "/r/b".into()]);
        let say = d.keys(b"\r", &[], &[], size());
        assert!(matches!(&say[..], [Do::Say(w)] if w.contains("being written")));
        d.drafted(Ok(("- a CLI".into(), None)));
        let got = d.keys(b"jt\r", &[], &[], size());
        let [Do::Start(chat, to)] = &got[..] else {
            panic!("{got:?}");
        };
        assert_eq!(*chat, 4);
        assert_eq!(to.cwd, PathBuf::from("/r/b"));
        assert_eq!((to.agent.as_str(), to.model.as_str()), ("claude", ""));
        assert_eq!((to.transcript, to.profile), (false, None));
        assert_eq!(to.summary, "- a CLI");
        // A second ↩ waits on the first.
        assert!(d.keys(b"\r", &[], &[], size()).is_empty());
        d.refused("no folder".into());
        assert!(!d.starting);
    }

    #[test]
    fn a_and_s_change_the_agent_and_steering_and_esc_cancels() {
        let mut d = Dialog::new(4, "trip".into(), vec!["/r/a".into()]);
        d.drafted(Err("no reply".into()));
        // No summary came: an empty one to write, never a start on nothing.
        let said = d.keys(b"\r", &[], &[], size());
        assert!(matches!(&said[..], [Do::Say(w)] if w.contains("empty")));
        d.edited(" mine \n".into());
        let got = d.keys(b"aas\r", &[], &[], size());
        let [Do::Start(_, to)] = &got[..] else {
            panic!("{got:?}");
        };
        assert_eq!((to.agent.as_str(), to.model.as_str()), ("claude", "sonnet"));
        assert_eq!(to.profile, Some(ContextProfile::Lean));
        assert_eq!(to.summary, "mine");
        let mut d = Dialog::new(4, "trip".into(), vec![]);
        assert_eq!(d.keys(b"\x1b", &[], &[], size()), [Do::Cancel]);
        assert!(matches!(&d.keys(b"e", &[], &[], size())[..], [Do::Say(_)]));
    }
}
