//! Builds the web app (`web/`) with npm into `OUT_DIR/dist`, which `lib.rs` embeds.
//! The output isn't committed: with hashed file names, any two branches that touched
//! the app conflicted in it (backlog #628). `VALK_SKIP_WEB=1` builds `valk` without
//! the app, for a machine without Node.

use std::path::{Path, PathBuf};
use std::process::{Command, exit};
use std::{env, fs};

/// The oldest Node that builds the app: what Vite asks for, on the version CI uses.
/// `install.sh` checks for the same one.
const NODE: (u32, u32) = (22, 12);

/// Everything in `web/` that ends up in the build.
const INPUTS: [&str; 7] = [
    "src",
    "public",
    "index.html",
    "package.json",
    "package-lock.json",
    "vite.config.ts",
    "tsconfig.json",
];

fn main() {
    let web = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../web");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("dist");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VALK_SKIP_WEB");
    if env::var("VALK_SKIP_WEB").is_ok_and(|v| !v.is_empty() && v != "0") {
        stub(&out);
        return;
    }
    for input in INPUTS {
        println!("cargo:rerun-if-changed={}", web.join(input).display());
    }

    check_node();
    install(&web);
    // Vite itself rather than `npm run`: on Windows npm is a batch file, which
    // OUT_DIR shouldn't have to pass through.
    run(Command::new("node")
        .arg("node_modules/vite/bin/vite.js")
        .args(["build", "--emptyOutDir", "--logLevel", "warn", "--outDir"])
        .arg(&out)
        .current_dir(&web));
}

fn check_node() {
    let found = match Command::new("node").arg("--version").output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        Err(_) => String::new(),
    };
    let mut parts = found.trim_start_matches('v').split('.');
    let mut part = || parts.next().and_then(|p| p.parse::<u32>().ok());
    if (part(), part()) >= (Some(NODE.0), Some(NODE.1)) {
        return;
    }
    let found = match found.as_str() {
        "" => "there is no `node` on PATH".to_owned(),
        version => format!("`node` on PATH is {version}"),
    };
    fail(&format!(
        "building valk's web app needs Node {}.{} or later, and {found}. \
         Install it from https://nodejs.org, or set VALK_SKIP_WEB=1 to build valk without the web app.",
        NODE.0, NODE.1
    ));
}

/// `npm ci`, when `node_modules` is missing or older than the lock file.
fn install(web: &Path) {
    // Two cargos can build one checkout at once (debug and release, or an editor's),
    // and `npm ci` starts by deleting `node_modules`.
    let lock = fs::File::create(web.join(".npm-ci.lock")).and_then(|f| f.lock().map(|()| f));
    let _lock = lock.unwrap_or_else(|e| fail(&format!("web/.npm-ci.lock: {e}")));
    let changed = |file: &str| fs::metadata(web.join(file)).and_then(|m| m.modified()).ok();
    // npm writes this one last, so an install cut short doesn't count.
    let installed = changed("node_modules/.package-lock.json");
    if installed.is_some() && installed >= changed("package-lock.json") {
        return;
    }
    let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
    run(Command::new(npm)
        .args([
            "ci",
            "--include=dev",
            "--ignore-scripts",
            "--prefer-offline",
        ])
        .args(["--no-audit", "--no-fund"])
        .current_dir(web));
}

/// Runs it quietly; its output is shown only when it fails.
fn run(command: &mut Command) {
    // Either value would change the build: `production` leaves Vite uninstalled,
    // `development` builds React's development version.
    command.env_remove("NODE_ENV");
    match command.output() {
        Ok(out) if out.status.success() => {}
        Ok(out) => fail(&format!(
            "building valk's web app failed: {command:?}: {}\n{}{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )),
        Err(e) => fail(&format!("building valk's web app failed: {command:?}: {e}")),
    }
}

fn fail(why: &str) -> ! {
    eprintln!("error: {why}");
    exit(1);
}

/// A page that says what's missing. It loads a hashed-style asset as the app does,
/// so a browser still notices when a real build takes its place.
fn stub(out: &Path) {
    let page = "<!doctype html><meta charset=\"utf-8\"><title>Valkyrie</title>\
        <script src=\"/assets/skipped.js\"></script>\
        <p>This valk was built without its web app (VALK_SKIP_WEB). \
        Build it again with Node installed and VALK_SKIP_WEB unset.\n";
    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out.join("assets"))
        .and_then(|()| fs::write(out.join("index.html"), page))
        .and_then(|()| fs::write(out.join("assets/skipped.js"), ""))
        .unwrap_or_else(|e| fail(&format!("{}: {e}", out.display())));
}
