//! Links in a session: finding the URL under a click, and opening it in a browser
//! on the machine the TUI runs on (Windows' from WSL). Over SSH there is no browser
//! here, so the link goes to the clipboard instead.

use std::process::{Command, Stdio};
use valkyrie_proto::Row;

/// Rows a link may run across, wrapped, above or below the clicked one.
const MAX_ROWS: u16 = 16;

/// The http(s) URL at cell (`x`, `y`) of `rows`, if there is one. A URL may run on
/// to the next row: one the terminal wrapped, or one a program broke at the edge
/// itself (Claude Code does), when it fills the row to the last column.
pub fn url_at(rows: &[Row], cols: u16, x: u16, y: u16) -> Option<String> {
    let cells = |y: u16| -> Vec<u8> {
        let row = rows.iter().find(|r| r.y == y);
        // A cell is its character when that is one ASCII byte; anything else
        // (wide, combining, blank) can't be in a URL here.
        crate::mouse::row_cells(row)
            .iter()
            .map(|c| match c.as_bytes() {
                [b] if b.is_ascii_graphic() => *b,
                _ => b' ',
            })
            .collect()
    };
    // Whether row `y` runs on into the next.
    let runs_on = |y: u16| -> bool {
        let row = rows.iter().find(|r| r.y == y);
        row.is_some_and(|r| r.wrapped) || {
            let c = cells(y);
            c.len() >= cols as usize && c.last().is_some_and(|&b| url_char(b))
        }
    };
    let mut top = y;
    while top > 0 && y - top < MAX_ROWS && runs_on(top - 1) {
        top -= 1;
    }
    let mut bottom = y;
    while bottom - y < MAX_ROWS && runs_on(bottom) && rows.iter().any(|r| r.y == bottom + 1) {
        bottom += 1;
    }
    let mut line = Vec::new();
    let mut at = 0;
    for row in top..=bottom {
        if row == y {
            at = line.len() + x as usize;
        }
        let mut c = cells(row);
        if row < bottom {
            c.resize(cols as usize, b' ');
        }
        line.extend(c);
    }
    url_in(&line, at)
}

/// The doc mentioned at cell (`x`, `y`) of `rows`, by its valk-id (backlog #311),
/// as the web app's chat finds them: see [`doc_spans`].
pub fn doc_at(rows: &[Row], x: u16, y: u16) -> Option<u32> {
    let row = rows.iter().find(|r| r.y == y);
    // One byte a cell, as `url_at` reads them, so a byte is a column.
    let line: String = crate::mouse::row_cells(row)
        .iter()
        .map(|c| match c.as_bytes() {
            [b] if b.is_ascii_graphic() => *b as char,
            _ => ' ',
        })
        .collect();
    doc_in(&line, x as usize)
}

/// The markdown or text file named at cell (`x`, `y`) of `rows` (ADR-0021 item
/// 9): a path ending in `.md`, `.markdown` or `.txt`, as written. The daemon
/// decides whether it opens.
pub fn file_at(rows: &[Row], x: u16, y: u16) -> Option<String> {
    let row = rows.iter().find(|r| r.y == y);
    let line: String = crate::mouse::row_cells(row)
        .iter()
        .map(|c| match c.as_bytes() {
            [b] if b.is_ascii_graphic() => *b as char,
            _ => ' ',
        })
        .collect();
    file_in(&line, x as usize)
}

/// The path in `line` over byte `at`, if it names a markdown or text file.
fn file_in(line: &str, at: usize) -> Option<String> {
    let b = line.as_bytes();
    let part = |c: u8| c.is_ascii_alphanumeric() || b"._-/~".contains(&c);
    if !b.get(at).copied().is_some_and(part) {
        return None;
    }
    let start = (0..at)
        .rev()
        .take_while(|&i| part(b[i]))
        .last()
        .unwrap_or(at);
    let end = (at..b.len()).take_while(|&i| part(b[i])).last()? + 1;
    // Punctuation after it isn't part of it, nor is a click there.
    let word = line[start..end].trim_end_matches(['.', '-', '/']);
    if at >= start + word.len() {
        return None;
    }
    let word = word.strip_prefix("./").unwrap_or(word);
    let lower = word.to_ascii_lowercase();
    let named = [".md", ".markdown", ".txt"]
        .iter()
        .any(|e| lower.len() > e.len() && lower.ends_with(e));
    // `~` is the shell's, not a path in the repository.
    (named && !word.starts_with('~')).then(|| word.to_string())
}

/// The doc mentioned in `line` over byte `at`.
fn doc_in(line: &str, at: usize) -> Option<u32> {
    doc_spans(line)
        .into_iter()
        .find(|&(from, to, _)| (from..to).contains(&at))
        .map(|(_, _, id)| id)
}

/// Each doc `line` mentions, as (start, end, id): `valk doc read 8`, `valk doc
/// edit 8`, and how agents name docs in what they say: "doc 8", "doc #8", "docs 14
/// and 15" (#383). Not "doc 2.5" or "doc 8b". The same grammar as the web app's.
fn doc_spans(line: &str) -> Vec<(usize, usize, u32)> {
    let lower = line.to_ascii_lowercase();
    let b = lower.as_bytes();
    let word_start = |i: usize| i == 0 || !b[i - 1].is_ascii_alphanumeric();
    // An id at `from`, with an optional `#`: where it ends, and the id, which is
    // None for one too big to be a doc's.
    let id_at = |from: usize, hash: bool| -> Option<(usize, Option<u32>)> {
        let num = if hash && b.get(from) == Some(&b'#') {
            from + 1
        } else {
            from
        };
        let n = b[num.min(b.len())..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let end = num + n;
        let word = |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
        let decimal = b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit);
        (n > 0 && n <= 10 && !word(b.get(end)) && !decimal)
            .then(|| (end, lower[num..end].parse().ok()))
    };
    let mut out = Vec::new();
    let mut push = |from: usize, to: usize, id: Option<u32>| {
        if let Some(id) = id.filter(|&id| id > 0) {
            out.push((from, to, id));
        }
    };
    let mut i = 0;
    while i < b.len() {
        if !word_start(i) {
            i += 1;
            continue;
        }
        let rest = &lower[i..];
        if let Some(verb) = ["valk doc read ", "valk doc edit "]
            .iter()
            .find(|v| rest.starts_with(**v))
        {
            if let Some((end, id)) = id_at(i + verb.len(), false) {
                push(i, end, id);
                i = end;
                continue;
            }
        } else if let Some(word) = ["docs ", "doc "].iter().find(|w| rest.starts_with(**w))
            && let Some((mut end, id)) = id_at(i + word.len(), true)
        {
            push(i, end, id);
            // "docs 14 and 15": each id in the list.
            const SEPS: [&str; 6] = [", and ", ", & ", " and ", " & ", ", ", ","];
            let sep_at = |end: usize| SEPS.iter().find(|s| lower[end..].starts_with(**s));
            while *word == "docs "
                && let Some(sep) = sep_at(end)
                && let Some((next, id)) = id_at(end + sep.len(), true)
            {
                push(end + sep.len(), next, id);
                end = next;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// The URL in `line` covering byte `at`.
fn url_in(line: &[u8], at: usize) -> Option<String> {
    if !line.get(at).is_some_and(|&b| url_char(b)) {
        return None;
    }
    let mut start = at;
    while start > 0 && url_char(line[start - 1]) {
        start -= 1;
    }
    let mut end = at + 1;
    while end < line.len() && url_char(line[end]) {
        end += 1;
    }
    let word = std::str::from_utf8(&line[start..end]).ok()?;
    // The last scheme that starts at or before the click.
    let click = at - start;
    let from = word
        .match_indices("http")
        .map(|(i, _)| i)
        .filter(|&i| i <= click)
        .filter(|&i| word[i..].starts_with("https://") || word[i..].starts_with("http://"))
        .max()?;
    let url = trim_end(&word[from..]);
    let host = url.split_once("://")?.1;
    (from + url.len() > click && !host.is_empty()).then(|| url.to_owned())
}

/// Bytes that may be in a URL as it is printed; quotes, brackets for markup and
/// spaces end it.
fn url_char(b: u8) -> bool {
    b.is_ascii_graphic()
        && !matches!(
            b,
            b'<' | b'>' | b'"' | b'\'' | b'`' | b'{' | b'}' | b'|' | b'^' | b'\\'
        )
}

/// Drops punctuation that ends a sentence, and a closing bracket the URL didn't open.
fn trim_end(mut url: &str) -> &str {
    loop {
        let Some(last) = url.chars().last() else {
            return url;
        };
        let unopened =
            |open, close| last == close && url.matches(close).count() > url.matches(open).count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '*' | '_')
            || unopened('(', ')')
            || unopened('[', ']')
        {
            url = &url[..url.len() - 1];
        } else {
            return url;
        }
    }
}

/// What became of a link.
#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    Browser,
    /// Over SSH: put on the clipboard of the terminal in front of you.
    Copied,
}

#[cfg(test)]
thread_local! {
    /// What tests opened, instead of a browser.
    pub static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Whether tests are over SSH, whatever the shell they run in.
    pub static OVER_SSH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether tests run with no desktop, whatever the machine they run on.
    pub static NO_DESKTOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the opener says it can't, in tests.
    pub static REFUSES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether you're at another machine than the one this runs on.
pub(crate) fn over_ssh() -> bool {
    #[cfg(test)]
    return OVER_SSH.with(std::cell::Cell::get);
    #[cfg_attr(test, allow(unreachable_code))]
    {
        std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some()
    }
}

/// Opens `url` in a browser on this machine, or over SSH copies it.
pub fn open(url: &str) -> std::io::Result<Opened> {
    #[cfg(test)]
    {
        OPENED.with(|o| o.borrow_mut().push(url.to_owned()));
        return Ok(Opened::Browser);
    }
    #[cfg_attr(test, allow(unreachable_code))]
    if over_ssh() {
        crate::mouse::copy_to_clipboard(url)?;
        return Ok(Opened::Copied);
    }
    let mut child = opener()
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Reaped off the UI thread, so a slow opener never holds up a frame.
    std::thread::spawn(move || child.wait());
    Ok(Opened::Browser)
}

/// What opens a URL or a file here, the way the desktop does.
fn opener() -> Command {
    if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        Command::new("explorer.exe")
    } else if is_wsl() {
        // wslu's opener if it's there, else Windows' own (it takes a URL, and
        // with no shell between, `&` and the like are safe).
        if on_path("wslview") {
            Command::new("wslview")
        } else {
            Command::new("explorer.exe")
        }
    } else {
        Command::new("xdg-open")
    }
}

/// How long an opener gets to say it can't; one that shows the file itself runs on.
const REFUSES_IN: std::time::Duration = std::time::Duration::from_millis(700);

/// Opens the file at `path` in the program this desktop opens its kind with.
pub(crate) async fn open_file(path: &std::path::Path) -> Result<(), String> {
    let mut command = opener();
    // Windows' own opener knows no Linux path.
    if is_explorer(&command) && !cfg!(windows) && !cfg!(test) {
        let named = Command::new("wslpath").arg("-w").arg(path).output();
        let named = named.map_err(|e| e.to_string())?;
        if !named.status.success() {
            return Err("Windows can't find it".into());
        }
        command.arg(String::from_utf8_lossy(&named.stdout).trim());
    } else {
        command.arg(path);
    }
    hand_over(&mut command).await
}

/// Opens the page at `url` in this desktop's browser, and says if it couldn't.
pub(crate) async fn open_page(url: &str) -> Result<(), String> {
    let mut command = opener();
    command.arg(url);
    hand_over(&mut command).await
}

fn is_explorer(command: &Command) -> bool {
    command.get_program() == "explorer.exe"
}

/// Runs an opener, and waits a moment for it to say it can't.
async fn hand_over(command: &mut Command) -> Result<(), String> {
    const NOTHING: &str = "nothing here opens it";
    #[cfg(test)]
    {
        if REFUSES.with(std::cell::Cell::get) {
            return Err(NOTHING.into());
        }
        let what = command.get_args().last().unwrap_or_default();
        OPENED.with(|o| o.borrow_mut().push(what.to_string_lossy().into_owned()));
        return Ok(());
    }
    #[cfg_attr(test, allow(unreachable_code))]
    // It exits 1 whatever it did.
    let explorer = is_explorer(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let asked = std::time::Instant::now();
    while !explorer && asked.elapsed() < REFUSES_IN {
        match child.try_wait() {
            Ok(Some(ended)) if ended.success() => return Ok(()),
            Ok(Some(_)) => return Err(NOTHING.into()),
            _ => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Whether what's opened here shows up in front of you: not over SSH, nor on a
/// Linux machine with no desktop.
pub(crate) fn has_desktop() -> bool {
    #[cfg(test)]
    return !NO_DESKTOP.with(std::cell::Cell::get) && !over_ssh();
    #[cfg_attr(test, allow(unreachable_code))]
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let desktop =
        !cfg!(target_os = "linux") || is_wsl() || set("DISPLAY") || set("WAYLAND_DISPLAY");
    desktop && !over_ssh()
}

pub fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|r| r.to_ascii_lowercase().contains("microsoft"))
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use valkyrie_proto::{Span, Style};

    fn row(y: u16, text: &str, wrapped: bool) -> Row {
        Row {
            y,
            spans: vec![Span {
                x: 0,
                text: text.into(),
                style: Style::default(),
            }],
            wrapped,
        }
    }

    fn at(text: &str, x: usize) -> Option<String> {
        url_at(&[row(0, text, false)], 80, x as u16, 0)
    }

    #[test]
    fn finds_the_file_under_the_click() {
        let line = "Wrote docs/plan.md, NOTES.txt and src/main.rs.";
        assert_eq!(file_in(line, 8).as_deref(), Some("docs/plan.md"));
        assert_eq!(file_in(line, 22).as_deref(), Some("NOTES.txt"));
        assert_eq!(file_in(line, 36), None);
        assert_eq!(file_in(line, 2), None);
        assert_eq!(file_in("see ./README.md.", 8).as_deref(), Some("README.md"));
        assert_eq!(file_in("see ./README.md.", 15), None);
        assert_eq!(file_in("cat ~/x.md", 6), None);
        assert_eq!(
            file_in("/abs/DESIGN.md", 3).as_deref(),
            Some("/abs/DESIGN.md")
        );
    }

    #[test]
    fn finds_the_doc_under_the_click() {
        let doc = |text: &str, x: usize| doc_at(&[row(0, text, false)], x as u16, 0);
        let written = "doc 8 written: /home/me/docs/plan.md";
        assert_eq!(doc(written, 0), Some(8));
        assert_eq!(doc(written, 4), Some(8));
        assert_eq!(doc(written, 6), None, "past the mention");
        let read = "run valk doc read 12 now";
        assert_eq!(doc(read, 4), Some(12));
        assert_eq!(doc(read, 19), Some(12));
        assert_eq!(doc(read, 2), None);
        assert_eq!(doc("  valk doc edit 3 --base ab -", 10), Some(3));
        assert_eq!(doc("Wrote it up as doc #9.", 19), Some(9));
        assert_eq!(
            doc("doc #9999999999 or doc #4", 24),
            Some(4),
            "past a too-big one"
        );
        // How agents name docs in what they say (#383).
        let said = "Full write-up is doc 16: `/home/me/docs/x.md`";
        assert_eq!(doc(said, 17), Some(16));
        assert_eq!(doc(said, 22), Some(16));
        assert_eq!(doc(said, 23), None, "the colon after it");
        assert_eq!(doc("Recording it in Doc 16 so", 16), Some(16));
        assert_eq!(doc("doc 16 edited: x.md", 1), Some(16));
        let list = "Beyond docs 14 and 15: yes, docs #3, #4 & 5";
        assert_eq!(doc(list, 7), Some(14));
        assert_eq!(doc(list, 13), Some(14));
        assert_eq!(doc(list, 16), None, "the word between");
        assert_eq!(doc(list, 19), Some(15));
        assert_eq!(doc(list, 33), Some(3));
        assert_eq!(doc(list, 37), Some(4));
        assert_eq!(doc(list, 42), Some(5));
        assert_eq!(doc("docs 0 and 4", 11), Some(4));
        for text in [
            "doc 0",
            "doc 2.5",
            "the 2nd doc",
            "doc #0",
            "undoc #5",
            "valk doc list 3",
            "doc #12ab",
        ] {
            assert!((0..text.len()).all(|x| doc(text, x).is_none()), "{text}");
        }
    }

    #[test]
    fn finds_the_url_under_the_click() {
        let text = "see https://example.com/a?b=1&c=2 for more";
        assert_eq!(
            at(text, 4).as_deref(),
            Some("https://example.com/a?b=1&c=2")
        );
        assert_eq!(
            at(text, 20).as_deref(),
            Some("https://example.com/a?b=1&c=2")
        );
        assert_eq!(at(text, 2), None, "on a plain word");
        assert_eq!(at(text, 3), None, "on the space");
        assert_eq!(at("no links here", 4), None);
        assert_eq!(at("https:// alone", 2), None);
    }

    #[test]
    fn leaves_off_punctuation_and_markup_around_it() {
        assert_eq!(
            at("(https://x.dev/a_(b)).", 5).as_deref(),
            Some("https://x.dev/a_(b)")
        );
        assert_eq!(
            at("go to https://x.dev.", 8).as_deref(),
            Some("https://x.dev")
        );
        assert_eq!(
            at("[docs](https://x.dev/d)", 10).as_deref(),
            Some("https://x.dev/d")
        );
        assert_eq!(
            at("`http://localhost:8790`", 3).as_deref(),
            Some("http://localhost:8790")
        );
        assert_eq!(at("│https://x.dev│", 3).as_deref(), Some("https://x.dev"));
    }

    #[test]
    fn follows_a_url_onto_the_next_row() {
        // Wrapped by the terminal.
        let rows = [
            row(0, "go https://exa", true),
            row(1, "mple.com/x now", false),
        ];
        let want = Some("https://example.com/x".to_owned());
        assert_eq!(url_at(&rows, 14, 5, 0), want);
        assert_eq!(url_at(&rows, 14, 2, 1), want);
        // Broken at the edge by the program: a full row, not marked wrapped.
        let rows = [row(0, "go https://exa", false), row(1, "mple.com/x", false)];
        assert_eq!(url_at(&rows, 14, 3, 1), want);
        // A short row ends the URL.
        let rows = [row(0, "go https://ex", false), row(1, "ample", false)];
        assert_eq!(url_at(&rows, 14, 5, 0).as_deref(), Some("https://ex"));
    }

    #[test]
    fn wide_characters_before_a_url_keep_the_columns_right() {
        // 日 takes two cells, so the URL starts at column 3.
        let rows = [row(0, "日 https://x.dev", false)];
        assert_eq!(url_at(&rows, 40, 3, 0).as_deref(), Some("https://x.dev"));
        assert_eq!(url_at(&rows, 40, 1, 0), None);
    }
}
