//! What reads as a new screen or layout being built (backlog #734), from the text an
//! edit adds: a new UI file, or enough new markup. Text only, since it runs before
//! every edit an agent makes, and a rule of thumb: what it misses and what it takes
//! for a screen are in docs/backlog.md.

/// How many markup elements, or calls that draw, an item adds to files that are
/// already there before it counts as a new screen or layout. Over 400 merges here it
/// takes in a third of the features that touch UI, and one fix in 36.
pub const NEW_LAYOUT: u32 = 25;

/// Drawing calls a new Rust file needs to be a screen of its own.
const NEW_TUI_FILE: u32 = 3;

/// Files whose being new is a new piece of UI.
const UI: &[&str] = &["tsx", "jsx", "vue", "svelte", "css", "scss", "html"];

/// Folders whose files aren't the product's screens.
const ASIDE: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "__mocks__",
    "spec",
    "specs",
    "e2e",
    "fixtures",
    "stories",
    "docs",
    "doc",
    "examples",
    "dist",
    "build",
    "out",
    "target",
    "coverage",
    "vendor",
    "node_modules",
];

/// How a ratatui screen is drawn.
const DRAWS: &[&str] = &[
    "Layout::",
    "Constraint::",
    "Block::",
    "Paragraph::",
    "render_widget",
    "Line::from",
    "Span::",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Markup,
    Style,
    Rust,
}

fn kind(path: &str) -> Option<Kind> {
    let path = path.replace('\\', "/").to_lowercase();
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let (stem, ext) = name.rsplit_once('.')?;
    let kind = match ext {
        "css" | "scss" => Kind::Style,
        "rs" => Kind::Rust,
        ext if UI.contains(&ext) => Kind::Markup,
        _ => return None,
    };
    let aside = |d: &str| ASIDE.contains(&d) || d.contains("mockup") || d.contains("prototype");
    let tests = [".test", ".spec", ".stories", "_test", "_tests"];
    let tested = tests.iter().any(|t| stem.ends_with(t)) || stem == "tests";
    (!dirs.split('/').any(aside) && !tested && !stem.contains("mockup")).then_some(kind)
}

/// Whether `path`, inside its repository, is a file the rule looks at.
pub fn looks_at(path: &str) -> bool {
    kind(path).is_some()
}

/// What one change draws.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drew {
    /// A UI file that wasn't there.
    pub file: bool,
    pub marks: u32,
}

impl Drew {
    pub fn nothing(self) -> bool {
        self == Drew::default()
    }

    /// A new screen or layout, with the `had` an item drew before it.
    pub fn enough(self, had: u32) -> bool {
        self.file || had.saturating_add(self.marks) >= NEW_LAYOUT
    }
}

/// What replacing `old` with `new` in `path` draws. `there`: the file exists.
/// `ratatui`: whether the file it's in uses it, asked only of Rust that would count.
pub fn drew(path: &str, old: &str, new: &str, there: bool, ratatui: impl FnOnce() -> bool) -> Drew {
    let Some(kind) = kind(path) else {
        return Drew::default();
    };
    let marks = match kind {
        Kind::Style => 0,
        Kind::Markup => elements(new).saturating_sub(elements(old)),
        Kind::Rust => {
            let marks = draws(new).saturating_sub(draws(old));
            match marks > 0 && (new.contains("ratatui") || ratatui()) {
                true => marks,
                false => return Drew::default(),
            }
        }
    };
    Drew {
        file: !there && !new.trim().is_empty() && (kind != Kind::Rust || marks >= NEW_TUI_FILE),
        marks,
    }
}

/// Opening tags: `<` and a letter, closed or followed by a space. `Vec<T>` in a
/// component's code isn't one: something comes right before it.
fn elements(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut n = 0;
    for (i, _) in text.match_indices('<') {
        let rest = &bytes[i + 1..];
        let word = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
        let len = rest.iter().take_while(|b| word(b)).count();
        let starts = rest.first().is_some_and(u8::is_ascii_alphabetic);
        let ends = rest
            .get(len)
            .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'));
        let generic = i > 0 && word(&bytes[i - 1]);
        n += u32::from(starts && ends && !generic);
    }
    n
}

fn draws(text: &str) -> u32 {
    let line = |l: &str| DRAWS.iter().any(|d| l.contains(d));
    text.lines().filter(|l| line(l)).count() as u32
}

/// What a `git diff --unified=0` draws, over every file the rule looks at. `ratatui`
/// says whether the file at a path uses it.
pub fn diff(diff: &str, ratatui: impl Fn(&str) -> bool) -> Drew {
    let mut all = Drew::default();
    for file in diff.split("\ndiff --git ") {
        let mut lines = file.lines();
        let path = lines
            .by_ref()
            .find_map(|l| l.strip_prefix("+++ b/"))
            .unwrap_or_default();
        if !looks_at(path) {
            continue;
        }
        let there = !file.lines().any(|l| l == "--- /dev/null");
        let (mut old, mut new) = (String::new(), String::new());
        for l in lines {
            let (to, l) = match (l.strip_prefix('+'), l.strip_prefix('-')) {
                (Some(l), _) => (&mut new, l),
                (_, Some(l)) => (&mut old, l),
                _ => continue,
            };
            to.push_str(l);
            to.push('\n');
        }
        let one = drew(path, &old, &new, there, || ratatui(path));
        all.file |= one.file;
        all.marks = all.marks.saturating_add(one.marks);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, old: &str, new: &str, there: bool) -> Drew {
        drew(path, old, new, there, || false)
    }

    #[test]
    fn a_new_ui_file_is_a_screen_and_a_test_or_mockup_isnt() {
        let new = |path: &str| at(path, "", "<p>hi</p>", false).enough(0);
        for path in ["web/src/Alerts.tsx", "app/a.vue", "src/a.css", "a.HTML"] {
            assert!(new(path), "{path}");
        }
        for path in [
            "web/src/Alerts.test.tsx",
            "tests/page.html",
            "docs/page.html",
            "web/dist/index.html",
            "mockups/alerts.html",
            "design/alerts-mockup.html",
            "src/Button.stories.tsx",
            "src/api.ts",
            "README.md",
            "Makefile",
        ] {
            assert!(!new(path), "{path}");
        }
        assert!(!at("a.tsx", "", "<p>hi</p>", true).enough(0), "it's there");
    }

    #[test]
    fn enough_new_markup_is_a_layout_and_a_small_fix_isnt() {
        let rows = |n: usize| "<li className=\"row\">x</li>\n".repeat(n);
        let few = at("a.tsx", "", &rows(24), true);
        assert_eq!(few.marks, 24);
        assert!(!few.enough(0));
        assert!(few.enough(1), "over several edits");
        // Text rewritten in place draws nothing new.
        let same = at("a.tsx", &rows(60), &rows(60).replace('x', "y"), true);
        assert!(same.nothing());
        let code = "const a = useState<string>(); if (a <b) {} f<T>(x); </li>";
        assert_eq!(elements(code), 0, "code isn't markup");
        assert_eq!(elements("<Nav.Item/><my-tag a>< p>"), 2);
        assert!(at("a.css", "", ".a { display: grid }", true).nothing());
    }

    #[test]
    fn rust_counts_only_where_it_draws_a_terminal() {
        let draw = "frame.render_widget(Paragraph::new(x), a);\n".repeat(3);
        assert!(at("src/a.rs", "", &draw, false).nothing(), "no ratatui");
        let ours = format!("use ratatui::Frame;\n{draw}");
        assert!(at("src/a.rs", "", &ours, false).enough(0));
        assert!(!at("src/a.rs", "", &ours, true).enough(0));
        let known = drew("src/a.rs", "", &draw, true, || true);
        assert_eq!(known.marks, 3, "the file says so");
        let plain = drew("src/a.rs", "", "fn a() {}", false, || panic!("not read"));
        assert!(plain.nothing());
    }

    #[test]
    fn a_diff_adds_up_over_its_files() {
        let text = "diff --git a/web/a.tsx b/web/a.tsx\nindex 1..2 100644\n--- a/web/a.tsx\n+++ b/web/a.tsx\n@@ -1 +1,2 @@\n-<p>a</p>\n+<p>b</p>\n+<b>c</b>\ndiff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -0,0 +1 @@\n+<p>no</p>\n";
        let of = |t: &str| diff(t, |_| false);
        assert_eq!(
            of(text),
            Drew {
                file: false,
                marks: 1
            }
        );
        let new = text.replacen("--- a/web/a.tsx", "--- /dev/null", 1);
        assert!(of(&new).file);
        assert!(of("").nothing());
    }
}
