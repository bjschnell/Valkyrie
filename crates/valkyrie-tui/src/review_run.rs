//! The review run (backlog #365, doc 15 G4): `↩` on an Inbox `merge PR` row
//! steps through the merge-ready pull requests in the merge order, in the
//! Inbox's detail column. Each shows its CI state, its place in the order and
//! what it collides with, its session's wrap-up, and its diff (`diff::Page`:
//! j/k pick a file, `↩` reads it). `m` merges it, as you, one at a time; `c`
//! writes a comment its session hears as its next prompt; `→` skips it; `o`
//! opens it in the browser; esc leaves. `p` swaps the diff for the proof of the
//! item's "Done when" lines (`check_proof`, backlog #736), where it has any.

use crate::check_proof;
use crate::diff;
use crate::keysheet::Keys;
use crate::next_key;
use crate::prs;
use crate::theme::Theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use valkyrie_context::review::Review;
use valkyrie_proto::{PrProof, PrReview};

/// What a key in the run asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Do {
    Leave,
    /// Merge this pull request.
    Merge(String),
    /// Send this comment to the pull request's session.
    Comment(String, String),
    /// Read this pull request (the next one, after a skip or a merge).
    Load(String),
    /// Open this pull request in the browser.
    Open(String),
    /// Open this picture (item, name) of this pull request's proof.
    Picture(String, crate::picture_view::Kept),
}

/// One run through the merge-ready pull requests.
#[derive(Debug)]
pub(crate) struct Run {
    /// The pull requests, by URL, in the merge order as it was when the run began.
    queue: Vec<String>,
    /// The one on show.
    at: usize,
    /// What the daemon said of it; `None` while it's read.
    got: Option<Result<PrReview, String>>,
    diff: diff::Page,
    /// The proof, while it's on show in the diff's place.
    proof: Option<check_proof::View>,
    /// A comment being written.
    typing: Option<String>,
    /// A merge or comment under way: what to say meanwhile.
    busy: Option<String>,
    merged: usize,
}

impl Run {
    /// A run over `queue`, already in merge order; `None` when it's empty.
    pub(crate) fn new(queue: Vec<String>) -> Option<Run> {
        (!queue.is_empty()).then(|| Run {
            queue,
            at: 0,
            got: None,
            diff: diff::Page::default(),
            proof: None,
            typing: None,
            busy: None,
            merged: 0,
        })
    }

    /// The pull request on show.
    pub(crate) fn url(&self) -> Option<&str> {
        self.queue.get(self.at).map(String::as_str)
    }

    /// The daemon's read of `url`; one for a PR no longer on show is dropped.
    pub(crate) fn loaded(&mut self, url: &str, got: Result<PrReview, String>) {
        if self.url() != Some(url) {
            return;
        }
        self.diff = diff::Page::default();
        self.proof = None;
        match &got {
            Ok(r) => self.diff.loaded(Ok(Review {
                root: r.url.clone(),
                branch: r.watched.branch.clone(),
                files: r.files.clone(),
                omitted: r.omitted,
            })),
            Err(e) => self.diff.loaded(Err(e.clone())),
        }
        self.got = Some(got);
    }

    pub(crate) fn set_busy(&mut self, what: Option<String>) {
        self.busy = what;
    }

    /// `url` merged: the next one, read again, since the merge may have changed
    /// what it collides with. `None`: that was the last.
    pub(crate) fn merged(&mut self, url: &str) -> Option<Do> {
        self.busy = None;
        if self.url() != Some(url) {
            return None;
        }
        self.merged += 1;
        self.queue.remove(self.at);
        self.next_from_here()
    }

    /// Skips the one on show, for this run only.
    fn skip(&mut self) -> Option<Do> {
        self.at += 1;
        self.next_from_here()
    }

    fn next_from_here(&mut self) -> Option<Do> {
        self.got = None;
        self.diff = diff::Page::default();
        self.proof = None;
        self.typing = None;
        self.url().map(|u| Do::Load(u.to_owned()))
    }

    /// What the run did, for when it ends.
    pub(crate) fn summary(&self) -> String {
        let skipped = self.at.min(self.queue.len());
        match (self.merged, skipped) {
            (0, 0) => "review run over".into(),
            (m, 0) => format!("review run over: merged {m}"),
            (0, s) => format!("review run over: skipped {s}"),
            (m, s) => format!("review run over: merged {m}, skipped {s}"),
        }
    }

    /// Keys while the run has the keyboard. `None` with nothing for the app to do.
    pub(crate) fn keys(&mut self, mut bytes: &[u8]) -> Option<Do> {
        while !bytes.is_empty() {
            let key = next_key(bytes);
            let whole = key.len() == bytes.len();
            bytes = &bytes[key.len()..];
            if let Some(d) = self.key(key, whole) {
                return Some(d);
            }
        }
        None
    }

    fn key(&mut self, key: &[u8], whole: bool) -> Option<Do> {
        if let Some(text) = &mut self.typing {
            match key {
                b"\r" | b"\n" => {
                    let text = std::mem::take(text).trim().to_owned();
                    self.typing = None;
                    let url = self.url()?.to_owned();
                    return (!text.is_empty()).then_some(Do::Comment(url, text));
                }
                b"\x1b" if whole => self.typing = None,
                [0x7f] | [0x08] => {
                    text.pop();
                }
                [0x15] => text.clear(),
                _ => {
                    if let Ok(s) = std::str::from_utf8(key) {
                        text.extend(s.chars().filter(|c| !c.is_control()));
                    }
                }
            }
            return None;
        }
        let url = self.url()?.to_owned();
        if self.busy.is_some() {
            // Merging: only leaving, which doesn't stop it.
            return (key == b"\x1b" && whole).then_some(Do::Leave);
        }
        match key {
            b"m" if matches!(self.got, Some(Ok(_))) => Some(Do::Merge(url)),
            b"c" => {
                self.typing = Some(String::new());
                None
            }
            b"\x1b[C" | b"\x1bOC" => self.skip().or(Some(Do::Leave)),
            b"o" => Some(Do::Open(url)),
            _ => match self.proof_key(key, whole) {
                Some(does) => does,
                None => self.diff.keys(key).then_some(Do::Leave),
            },
        }
    }

    /// The proof of what's on show, if its item has "Done when" lines.
    fn proven(&self) -> Option<&PrProof> {
        self.got.as_ref()?.as_ref().ok()?.proof.as_ref()
    }

    /// Keys for the proof: `p` shows and hides it, and while it's on show the rest
    /// are its own. `None` for a key that isn't.
    fn proof_key(&mut self, key: &[u8], whole: bool) -> Option<Option<Do>> {
        let (url, proof) = (self.url()?.to_owned(), self.proven()?.clone());
        if key == b"p" {
            self.proof = match self.proof {
                Some(_) => None,
                None => Some(check_proof::View::default()),
            };
            return Some(None);
        }
        let view = self.proof.as_mut()?;
        match key {
            b"\x1b" if !whole => {}
            b"\x1b" | b"q" | [0x03] => self.proof = None,
            _ => {
                let picture = view.key(key, &proof);
                return Some(picture.map(|shot| Do::Picture(url, shot)));
            }
        }
        Some(None)
    }

    /// A comment is being typed.
    pub(crate) fn typing(&self) -> bool {
        self.typing.is_some()
    }

    /// The run's keys as it stands.
    pub(crate) fn shown_keys(&self) -> Keys {
        if self.typing.is_some() {
            return Keys::typing("Comment")
                .key("↩", "send")
                .key("esc", "cancel");
        }
        let run = Keys::page("On this pull request");
        if self.busy.is_some() {
            return run.key("esc", "leave");
        }
        let read = matches!(self.got, Some(Ok(_)));
        if let (Some(view), Some(proof)) = (&self.proof, self.proven()) {
            let run = match view.hint(proof) {
                Some(does) => run.key("↩", does),
                None => run,
            };
            return run
                .key("m", "merge")
                .key("p", "diff")
                .key("c", "comment")
                .key("→", "skip")
                .key("o", "browser")
                .moves()
                .key("esc", "back to the diff");
        }
        run.key_if(read, "m", "merge")
            .key("c", "comment")
            .key("→", "skip")
            .key("o", "browser")
            .key_if(self.proven().is_some(), "p", "the proof")
            .group("In its diff")
            .keys(self.diff.shown_rows())
            .key(
                "esc",
                if self.diff.reading() {
                    "back to the files"
                } else {
                    "leave"
                },
            )
    }

    /// The pull request's header over its diff, in `area`.
    pub(crate) fn draw(&self, frame: &mut ratatui::Frame, area: Rect, t: &Theme) {
        frame.render_widget(Clear, area);
        if let Some(proof) = self.proven() {
            return self.draw_proven(frame, area, proof, t);
        }
        let lines = self.with_status(self.header(t), t);
        let height = (lines.len() as u16 + 2).min(area.height / 2).max(3);
        let [top, rest] =
            Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(area);
        let block = self.block(t);
        let inner = block.inner(top);
        frame.render_widget(block, top);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
        if rest.height > 2 {
            self.diff.draw_in(frame, rest, t);
        }
    }

    fn block(&self, t: &Theme) -> Block<'static> {
        let title = Line::from(vec![
            " review run ".fg(t.fg).bold(),
            format!("{} of {} ", self.at + 1, self.queue.len()).fg(t.muted),
        ]);
        crate::frame_block(title, t)
    }

    /// The same for an item with "Done when" lines: a line each under the rest of the
    /// header, cut so the diff keeps half the screen, or all of the proof below it.
    fn draw_proven(&self, frame: &mut ratatui::Frame, area: Rect, proof: &PrProof, t: &Theme) {
        let width = area.width.saturating_sub(2).max(1);
        let text = |lines| Paragraph::new(lines).wrap(Wrap { trim: true });
        let rows = |p: &Paragraph| u16::try_from(p.line_count(width)).unwrap_or(u16::MAX);
        let mut head = self.header(t);
        if self.proof.is_some() {
            // The pull request and its state.
            head.truncate(2);
        }
        let (head, status) = (text(head), text(self.with_status(Vec::new(), t)));
        let most = area.height.div_ceil(2).saturating_sub(2).max(1);
        let status_rows = rows(&status).min(most);
        let left = most - status_rows;
        let list = match self.proof {
            Some(_) => Vec::new(),
            // A long word from its agent doesn't push the lines out.
            None => check_proof::list(proof, width, left.saturating_sub(rows(&head).min(4)), t),
        };
        let list_rows = (list.len() as u16).min(left);
        let head_rows = rows(&head).min(left - list_rows);
        let height = head_rows + list_rows + status_rows + 2;
        let [top, rest] =
            Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(area);
        let block = self.block(t);
        let inner = block.inner(top);
        frame.render_widget(block, top);
        let [a, b, c] = Layout::vertical([
            Constraint::Length(head_rows),
            Constraint::Length(list_rows),
            Constraint::Length(status_rows),
        ])
        .areas(inner);
        frame.render_widget(head, a);
        frame.render_widget(Paragraph::new(list), b);
        frame.render_widget(status, c);
        match &self.proof {
            Some(view) => view.draw(frame, rest, proof, crate::now_ms(), t),
            None if rest.height > 2 => self.diff.draw_in(frame, rest, t),
            None => {}
        }
    }

    fn header(&self, t: &Theme) -> Vec<Line<'static>> {
        let url = self.url().unwrap_or_default();
        let mut lines = Vec::new();
        let r = match &self.got {
            None => {
                lines.push(Line::from(vec![
                    prs::number(url).fg(t.fg).bold(),
                    "  reading it…".fg(t.muted),
                ]));
                return lines;
            }
            Some(Err(e)) => {
                lines.push(prs::number(url).fg(t.fg).bold().into());
                lines.push(format!("couldn't read it: {e}").fg(t.needs).into());
                return lines;
            }
            Some(Ok(r)) => r,
        };
        let mut head = vec![prs::number(url).fg(t.fg).bold()];
        if !r.title.is_empty() {
            head.push(format!("  {}", r.title).fg(t.fg));
        }
        lines.push(Line::from(head));
        let w = &r.watched;
        let mut state = vec![
            "● ".fg(prs::color(w.state, t)),
            w.state.label().fg(prs::color(w.state, t)),
        ];
        if !w.detail.is_empty() && w.detail != w.state.label() {
            state.push(format!(" · {}", w.detail).fg(t.secondary()));
        }
        if let Some(n) = w.order {
            state.push(format!(" · {} to merge", prs::ordinal(n)).fg(t.muted));
        }
        lines.push(Line::from(state));
        match &w.merge_note {
            Some(note) => lines.push(note.clone().fg(t.needs).into()),
            None => lines.push("collides with no other open PR".fg(t.muted).into()),
        }
        if let Some(h) = &r.handoff {
            if !h.done.is_empty() {
                lines.push(Line::from(vec![
                    "done ".fg(t.muted),
                    h.done.clone().fg(t.fg),
                ]));
            }
            if !h.left.is_empty() {
                lines.push(Line::from(vec![
                    "left ".fg(t.muted),
                    h.left.join(", ").fg(t.fg),
                ]));
            }
        } else if r.session.is_none() {
            lines.push(
                "its session has ended: a comment resumes it"
                    .fg(t.muted)
                    .into(),
            );
        }
        if let Some(e) = &r.diff_error {
            lines.push(e.clone().fg(t.needs).into());
        }
        lines
    }

    /// The comment being written, or what's under way, under the rest.
    fn with_status(&self, mut lines: Vec<Line<'static>>, t: &Theme) -> Vec<Line<'static>> {
        if let Some(text) = &self.typing {
            lines.push(Line::from(vec![
                "comment › ".fg(t.accent),
                Span::from(text.clone()).fg(t.fg),
                "▏".fg(t.accent),
            ]));
        } else if let Some(busy) = &self.busy {
            lines.push(busy.clone().fg(t.working).into());
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{PrState, WatchedPr};

    fn url(n: u32) -> String {
        format!("https://github.com/o/r/pull/{n}")
    }

    fn review(n: u32) -> PrReview {
        PrReview {
            url: url(n),
            title: format!("pr {n}"),
            watched: WatchedPr {
                url: url(n),
                project: "/r".into(),
                item: None,
                branch: Some(format!("b{n}")),
                state: PrState::Green,
                detail: String::new(),
                read_at: 1,
                order: Some(n),
                merge_note: None,
                review: None,
                checks: None,
                approval: None,
                theirs: false,
            },
            handoff: None,
            session: Some(1),
            files: Vec::new(),
            omitted: 0,
            diff_error: None,
            proof: None,
        }
    }

    #[test]
    fn an_empty_queue_is_no_run() {
        assert!(Run::new(Vec::new()).is_none());
    }

    /// m waits on the read; a merge moves to the next, read again; → skips; the
    /// last one ends the run.
    #[test]
    fn merge_skip_and_the_end() {
        let mut run = Run::new(vec![url(1), url(2), url(3)]).unwrap();
        assert_eq!(run.keys(b"m"), None, "nothing to merge before it's read");
        run.loaded(&url(1), Ok(review(1)));
        assert_eq!(run.keys(b"m"), Some(Do::Merge(url(1))));
        run.set_busy(Some("merging…".into()));
        assert_eq!(run.keys(b"m"), None, "one merge at a time");
        assert_eq!(run.merged(&url(1)), Some(Do::Load(url(2))));
        // A late read of one no longer on show is dropped.
        run.loaded(&url(1), Ok(review(1)));
        assert_eq!(run.keys(b"m"), None);
        run.loaded(&url(2), Ok(review(2)));
        assert_eq!(run.keys(b"\x1b[C"), Some(Do::Load(url(3))));
        assert_eq!(run.keys(b"o"), Some(Do::Open(url(3))));
        assert_eq!(run.keys(b"\x1b[C"), Some(Do::Leave), "past the last");
        assert_eq!(run.summary(), "review run over: merged 1, skipped 2");
    }

    #[test]
    fn a_comment_is_typed_then_sent_or_dropped() {
        let mut run = Run::new(vec![url(4)]).unwrap();
        run.loaded(&url(4), Ok(review(4)));
        assert_eq!(run.keys(b"c"), None);
        assert!(run.typing());
        // m while typing is a letter, not a merge.
        assert_eq!(run.keys(b"fix m"), None);
        assert_eq!(run.keys(&[0x7f]), None);
        assert_eq!(run.keys(b"\r"), Some(Do::Comment(url(4), "fix".into())));
        assert!(!run.typing());
        run.keys(b"c");
        run.keys(b"nope");
        assert_eq!(run.keys(b"\x1b"), None);
        assert!(!run.typing(), "esc drops the comment");
        assert_eq!(run.keys(b"\x1b"), Some(Do::Leave));
    }
}
