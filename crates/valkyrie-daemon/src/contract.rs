//! Contract tripwires (backlog #351): a clean merge that still breaks the build.
//! `git merge-tree` (the overlap watch, backlog #347) sees two agents' lines
//! meet; it can't see agent A change what a function takes while agent B, in
//! another worktree, adds new calls to the old one. A's own build catches the
//! call sites already on its branch; B's new ones it never sees.
//!
//! So each poll reads every live agent's diff from where its branch left the
//! default one to its snapshot, and:
//!
//! 1. in A's, finds the definitions whose line changed or went (a removal or a
//!    rename), by a per-language heuristic on the definition line itself: `fn`,
//!    `def`, `func`, `class`, `struct`, `interface`, `enum`, `trait`, `type`,
//!    `function`, an `export const`;
//! 2. in B's, counts the added lines that use one of those names, in files of
//!    the same language, leaving out B's own definitions of it;
//! 3. tells B, once per version of A's change, on its next prompt or edit:
//!    "session #3 api is changing `fn parse(cfg)` to `fn parse(cfg, opts)` in
//!    src/config.rs; your branch adds 4 lines that use `parse`".
//!
//! When both change the definition, it's a conflict over those lines and the
//! owner rules (backlog #349) settle it, so neither hears a tripwire. A only
//! moved or reformatted line isn't a change. A signature spread over several
//! lines changes unseen when its first line doesn't: a heuristic, not a parser.

use crate::activity::plain;
use std::collections::BTreeMap;
use valkyrie_proto::SessionId;

const MAX_SIG: usize = 120;
const MAX_NAME: usize = 40;
const MAX_FILE: usize = 80;
/// The most tripwires named in one note; the rest are counted.
const SHOWN: usize = 4;
/// Past this much diff a side's changes aren't read: a vendored tree or a
/// generated file, not a contract.
pub(crate) const MAX_DIFF: usize = 4 << 20;

/// Names too common to tell one definition from another's by name alone.
const COMMON: &[&str] = &[
    "new",
    "main",
    "default",
    "from",
    "into",
    "fmt",
    "init",
    "__init__",
    "run",
    "get",
    "set",
    "drop",
    "clone",
    "test",
    "call",
    "next",
    "len",
    "eq",
    "hash",
    "Error",
    "Result",
    "Self",
    "self",
    "this",
    "constructor",
    "render",
    "build",
    "parse_args",
    "setup",
    "teardown",
];

/// The lines one side's diff removes and adds, by file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Lines {
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

pub(crate) type Delta = BTreeMap<String, Lines>;

/// A `git diff -U0` read into each file's removed and added lines.
pub(crate) fn delta(diff: &str) -> Delta {
    let mut out = Delta::new();
    let mut file: Option<String> = None;
    let mut old: Option<String> = None;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            file = None;
            old = None;
        } else if let Some(p) = line.strip_prefix("--- ") {
            old = p.strip_prefix("a/").map(str::to_owned);
        } else if let Some(p) = line.strip_prefix("+++ ") {
            file = p.strip_prefix("b/").map(str::to_owned).or(old.take());
        } else if line.starts_with("@@") {
            continue;
        } else if let Some(f) = &file {
            if let Some(t) = line.strip_prefix('+') {
                out.entry(f.clone()).or_default().added.push(t.to_owned());
            } else if let Some(t) = line.strip_prefix('-') {
                out.entry(f.clone()).or_default().removed.push(t.to_owned());
            }
        }
    }
    out
}

/// Files whose names can call each other's: same language.
fn family(file: &str) -> &str {
    let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
    match ext {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => "js",
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => "c",
        "java" | "kt" | "kts" | "scala" => "jvm",
        "py" | "pyi" => "py",
        e => e,
    }
}

fn ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The words of a line, in order: identifiers and runs of anything else.
fn words(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let n = if ident_start(c) {
            rest.find(|c: char| !ident_char(c)).unwrap_or(rest.len())
        } else if c.is_whitespace() {
            let n = rest
                .find(|c: char| !c.is_whitespace())
                .unwrap_or(rest.len());
            rest = &rest[n..];
            continue;
        } else {
            c.len_utf8()
        };
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    out
}

/// The name a definition line defines, if it is one.
pub(crate) fn defines(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with("//") || t.starts_with('#') || t.starts_with('*') || t.starts_with("/*") {
        return None;
    }
    let w = words(t);
    let ident = |s: &str| s.chars().next().is_some_and(ident_start);
    let mut i = 0;
    // Modifiers in front of the keyword.
    while let Some(m) = w.get(i) {
        match *m {
            "pub" | "export" | "async" | "unsafe" | "extern" | "const" | "static" | "default"
            | "public" | "private" | "protected" | "abstract" | "final" | "open" | "data"
            | "sealed" | "declare" | "inline" => i += 1,
            // pub(crate), pub(super), extern "C"
            "(" => {
                i += w[i..].iter().position(|x| *x == ")")? + 1;
            }
            "\"" => {
                i += 1 + w[i + 1..].iter().position(|x| *x == "\"")? + 1;
            }
            _ => break,
        }
    }
    let kw = *w.get(i)?;
    let exported_const = matches!(kw, "let" | "var") || (i > 0 && w[i - 1] == "const");
    let name = match kw {
        "fn" | "def" | "class" | "struct" | "interface" | "enum" | "trait" | "type"
        | "function" | "union" => w.get(i + 1).copied().filter(|s| ident(s))?,
        "func" => match w.get(i + 1)? {
            // Go's method: func (r *T) Name(
            &"(" => {
                let close = i + 1 + w[i + 1..].iter().position(|x| *x == ")")?;
                w.get(close + 1).copied().filter(|s| ident(s))?
            }
            n if ident(n) => n,
            _ => return None,
        },
        // export const name = …, const name = (…) => … : only exported ones.
        n if exported_const && w.first() == Some(&"export") && ident(n) => n,
        _ => return None,
    };
    (name.len() >= 3 && !COMMON.contains(&name)).then_some(name)
}

/// A definition line as shown: trimmed, without the body's opening.
fn signature(line: &str) -> String {
    let t = line.trim();
    let t = t.trim_end_matches(['{', ':']).trim_end();
    plain(t, MAX_SIG)
}

fn same(a: &str, b: &str) -> bool {
    let squash = |s: &str| s.split_whitespace().collect::<String>();
    squash(a) == squash(b)
}

/// A definition one side changed: its line before, and after (`None`: gone,
/// or renamed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Contract {
    pub file: String,
    pub symbol: String,
    pub old: String,
    pub new: Option<String>,
}

/// The definitions `delta` changed or removed. One it adds as well as removes
/// unchanged only moved.
pub(crate) fn contracts(delta: &Delta) -> Vec<Contract> {
    let mut out = Vec::new();
    for (file, lines) in delta {
        let added: BTreeMap<&str, &str> = lines
            .added
            .iter()
            .filter_map(|l| defines(l).map(|n| (n, l.as_str())))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        for old in &lines.removed {
            let Some(name) = defines(old) else { continue };
            if !seen.insert(name) {
                continue;
            }
            let new = match added.get(name) {
                Some(n) if same(n, old) => continue,
                Some(n) => Some(signature(n)),
                None => None,
            };
            out.push(Contract {
                file: file.clone(),
                symbol: name.to_owned(),
                old: signature(old),
                new,
            });
        }
    }
    out
}

/// The lines `delta` adds in files of `family` that use `symbol`, not
/// counting its own definitions of it.
fn uses(delta: &Delta, fam: &str, symbol: &str) -> usize {
    delta
        .iter()
        .filter(|(f, _)| family(f) == fam)
        .flat_map(|(_, l)| &l.added)
        .filter(|l| defines(l) != Some(symbol) && words(l).contains(&symbol))
        .count()
}

/// Whether `delta` changed `symbol`'s definition in `file` itself.
fn redefines(delta: &Delta, file: &str, symbol: &str) -> bool {
    delta
        .get(file)
        .is_some_and(|l| l.removed.iter().any(|r| defines(r) == Some(symbol)))
}

/// A definition another live agent is changing that this one's branch adds
/// uses of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tripwire {
    pub by: SessionId,
    pub name: String,
    pub branch: String,
    pub contract: Contract,
    pub uses: usize,
}

/// One live agent's side, for [`tripwires`].
pub(crate) struct Side<'a> {
    pub session: SessionId,
    pub name: &'a str,
    pub branch: &'a str,
    /// Its repository, and its own checkout: agents sharing one share its files.
    pub repo: &'a std::path::Path,
    pub checkout: &'a std::path::Path,
    pub delta: &'a Delta,
}

/// For each session, the definitions other live agents in its repository, in
/// other checkouts, are changing that its branch adds uses of.
pub(crate) fn tripwires(sides: &[Side]) -> BTreeMap<SessionId, Vec<Tripwire>> {
    let changed: Vec<Vec<Contract>> = sides.iter().map(|s| contracts(s.delta)).collect();
    let mut out: BTreeMap<SessionId, Vec<Tripwire>> = BTreeMap::new();
    for me in sides {
        for (other, theirs) in sides.iter().zip(&changed) {
            if other.repo != me.repo || other.checkout == me.checkout {
                continue;
            }
            for c in theirs {
                if redefines(me.delta, &c.file, &c.symbol) {
                    continue;
                }
                let n = uses(me.delta, family(&c.file), &c.symbol);
                if n > 0 {
                    out.entry(me.session).or_default().push(Tripwire {
                        by: other.session,
                        name: other.name.to_owned(),
                        branch: other.branch.to_owned(),
                        contract: c.clone(),
                        uses: n,
                    });
                }
            }
        }
    }
    out
}

/// What an agent is told about tripwires it hasn't heard of (once per version
/// of the other agent's change, as `told` says). `None` when there's nothing new.
pub(crate) fn note(wires: &[Tripwire], mut told: impl FnMut(&str) -> bool) -> Option<String> {
    let fresh: Vec<&Tripwire> = wires
        .iter()
        .filter(|w| {
            let c = &w.contract;
            told(&format!(
                "contract {} {} {} {}",
                w.by,
                c.file,
                c.symbol,
                c.new.as_deref().unwrap_or("-")
            ))
        })
        .collect();
    if fresh.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = fresh
        .iter()
        .take(SHOWN)
        .map(|w| {
            let c = &w.contract;
            let what = match &c.new {
                Some(new) => format!("is changing `{}` to `{new}`", c.old),
                None => format!("removed or renamed `{}`", c.old),
            };
            let lines = if w.uses == 1 { "line" } else { "lines" };
            format!(
                "- session #{} {} ({}) {what} in {}; your branch adds {} {lines} that use `{}`.",
                w.by,
                plain(&w.name, MAX_NAME),
                plain(&w.branch, MAX_NAME),
                plain(&c.file, MAX_FILE),
                w.uses,
                c.symbol
            )
        })
        .collect();
    if fresh.len() > SHOWN {
        parts.push(format!("- and {} more.", fresh.len() - SHOWN));
    }
    Some(format!(
        "Another live agent is changing code your new code relies on; the two may merge \
         cleanly and still not build (Valkyrie, backlog #351):\n{}\n\
         Its change isn't merged yet: read its version on its branch and write your calls \
         to match, or ask the user if your work needs the old one.",
        parts.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn definition_lines_are_found_across_languages() {
        let cases = [
            ("pub fn parse(cfg: &Config) -> Result<()> {", Some("parse")),
            (
                "    pub(crate) async fn load_all(x: u32) {",
                Some("load_all"),
            ),
            ("pub(in crate::a) fn scoped() {", Some("scoped")),
            ("extern \"C\" fn ffi_call(x: i32);", Some("ffi_call")),
            ("def handle_request(self, req):", Some("handle_request")),
            ("func Parse(cfg Config) error {", Some("Parse")),
            (
                "func (s *Server) Serve(ctx context.Context) {",
                Some("Serve"),
            ),
            ("export function makeStore(opts) {", Some("makeStore")),
            ("export default class Widget extends Base {", Some("Widget")),
            ("export const useThing = (a, b) => {", Some("useThing")),
            ("interface Props {", Some("Props")),
            ("pub struct Config {", Some("Config")),
            ("const local = 3;", None),
            ("let x = parse(cfg);", None),
            ("// fn commented(x) {", None),
            ("pub fn new() -> Self {", None),
            ("    parse(cfg, opts)?;", None),
        ];
        for (line, want) in cases {
            assert_eq!(defines(line), want, "{line}");
        }
    }

    fn d(files: &[(&str, &[&str], &[&str])]) -> Delta {
        files
            .iter()
            .map(|(f, r, a)| {
                (
                    (*f).to_owned(),
                    Lines {
                        removed: r.iter().map(|s| (*s).to_owned()).collect(),
                        added: a.iter().map(|s| (*s).to_owned()).collect(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn a_changed_or_removed_definition_is_a_contract_and_a_moved_one_isnt() {
        let delta = d(&[(
            "src/config.rs",
            &[
                "pub fn parse(cfg: &Config) -> Out {",
                "fn helper_gone(x: u8) {",
                "fn moved_only(a: u8) {",
                "    old_body();",
            ],
            &[
                "pub fn parse(cfg: &Config, opts: Opts) -> Out {",
                "fn  moved_only(a: u8)  {",
                "fn brand_new() {",
            ],
        )]);
        assert_eq!(
            contracts(&delta),
            vec![
                Contract {
                    file: "src/config.rs".into(),
                    symbol: "parse".into(),
                    old: "pub fn parse(cfg: &Config) -> Out".into(),
                    new: Some("pub fn parse(cfg: &Config, opts: Opts) -> Out".into()),
                },
                Contract {
                    file: "src/config.rs".into(),
                    symbol: "helper_gone".into(),
                    old: "fn helper_gone(x: u8)".into(),
                    new: None,
                },
            ]
        );
    }

    fn side<'a>(session: SessionId, checkout: &'a str, delta: &'a Delta) -> Side<'a> {
        Side {
            session,
            name: if session == 1 { "api" } else { "web" },
            branch: "b",
            repo: Path::new("/r"),
            checkout: Path::new(checkout),
            delta,
        }
    }

    #[test]
    fn only_the_agent_adding_calls_to_a_changing_definition_hears_of_it() {
        // A changes parse's signature and updates its own call site.
        let a = d(&[
            (
                "src/config.rs",
                &["pub fn parse(cfg: &Config) -> Out {"],
                &["pub fn parse(cfg: &Config, opts: Opts) -> Out {"],
            ),
            (
                "src/main.rs",
                &["    parse(&cfg)?;"],
                &["    parse(&cfg, opts)?;"],
            ),
        ]);
        // B adds calls to it in Rust, and a same-named word in a TS file.
        let b = d(&[
            (
                "src/cli.rs",
                &[],
                &[
                    "    let out = parse(&cfg)?;",
                    "    // reparse, not parse_more",
                    "    config::parse(&c)?",
                ],
            ),
            ("web/x.ts", &[], &["parse(text)"]),
        ]);
        // C adds unrelated code.
        let c = d(&[("src/other.rs", &[], &["fn unrelated() { work(); }"])]);
        let wires = tripwires(&[side(1, "/a", &a), side(2, "/b", &b), side(3, "/c", &c)]);
        assert_eq!(wires.keys().copied().collect::<Vec<_>>(), vec![2]);
        let w = &wires[&2];
        assert_eq!(w.len(), 1);
        assert_eq!((w[0].by, w[0].uses), (1, 2));

        let mut heard = std::collections::BTreeSet::new();
        let says = note(w, |k| heard.insert(k.to_owned())).unwrap();
        assert!(
            says.contains(
                "session #1 api (b) is changing `pub fn parse(cfg: &Config) -> Out` to \
                 `pub fn parse(cfg: &Config, opts: Opts) -> Out` in src/config.rs; your branch \
                 adds 2 lines that use `parse`."
            ),
            "{says}"
        );
        // Once per version of the change.
        assert_eq!(note(w, |k| heard.insert(k.to_owned())), None);

        // Both changing the definition is a conflict for the owner rules, not this.
        let b2 = d(&[
            (
                "src/config.rs",
                &["pub fn parse(cfg: &Config) -> Out {"],
                &["pub fn parse(cfg: Config) -> Out {"],
            ),
            ("src/cli.rs", &[], &["    parse(cfg)?;"]),
        ]);
        assert!(tripwires(&[side(1, "/a", &a), side(2, "/b", &b2)]).is_empty());
        // Nor do agents in one checkout, which share every file.
        assert!(tripwires(&[side(1, "/a", &a), side(2, "/a", &b)]).is_empty());
    }

    #[test]
    fn a_unified_diff_reads_into_removed_and_added_lines() {
        let diff = "diff --git a/src/x.rs b/src/x.rs\n--- a/src/x.rs\n+++ b/src/x.rs\n\
                    @@ -1 +1 @@\n-fn old_one(a: u8) {\n+fn old_one(a: u16) {\n\
                    diff --git a/n.py b/n.py\nnew file mode 100644\n--- /dev/null\n+++ b/n.py\n\
                    @@ -0,0 +1 @@\n+old_one(3)\n";
        let got = delta(diff);
        assert_eq!(got["src/x.rs"].removed, vec!["fn old_one(a: u8) {"]);
        assert_eq!(got["src/x.rs"].added, vec!["fn old_one(a: u16) {"]);
        assert_eq!(got["n.py"].added, vec!["old_one(3)"]);
    }
}
