//! A session's pictures in the TUI (backlog #771): drawn over SSH and from another
//! machine, and what a terminal that draws none gets. The terminal is a daemon's
//! session, so what a test reads is what the TUI handed it.
#![cfg(target_os = "linux")]

mod common;
#[path = "common/tui.rs"]
mod tui;

use tui::{BIN, DONE, ON, PROMPT, Setup, Tui};

const ESC: &str = "\x1b";
const SIZE: (u16, u16) = (140, 40);
const OVER_SSH: &str = "SSH_CONNECTION=1";
/// The picture in the column, and the one over the session, as the terminal is told.
const COLUMN: &str = "i=1986096129,";
const BIG: &str = "i=1986096130,";

/// A session whose agent showed a picture larger than the screen.
fn shows(s: &Setup) {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3000, 1000)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    std::fs::write(s.repo.join("after.png"), png.into_inner()).unwrap();
    std::fs::write(s.repo.join("flow.html"), "<p>hi").unwrap();
    let show = format!(
        "{BIN} show flow.html --label Flow && {BIN} show after.png --label After && echo shown; exec cat"
    );
    s.valk(&["new", "--name", "shows", "--", "sh", "-c", &show]);
}

/// Its pictures listed beside it, the cursor on the newest.
fn listed(t: &Tui) {
    t.press("\x1b1", &["shown"]);
    t.press("\x1cD", &["picture After", "page Flow"]);
}

#[test]
fn over_ssh_enter_draws_it_enter_enlarges_it_and_esc_goes_back() {
    let mut t = Tui::open_as("draw", SIZE, OVER_SSH, shows);
    t.watch(SIZE, true);
    listed(&t);
    t.draws("\r", &format!("a=t,f=100,t=d,{COLUMN}"));
    let (x, y, _) = t.draws("", &format!("a=p,{COLUMN}"));
    assert!(x > SIZE.0 / 2 && y >= 2, "in the column: {x},{y}");
    let on = t.sees(&["After picture · <1m · 3000×1000"]);
    assert!(on.contains("shown"), "the panes are still there: {on}");
    // A popup isn't under it, and it's back after.
    t.draws("?", &format!("a=d,d=i,{COLUMN}"));
    t.sees(&["enlarge", "back to the list"]);
    t.draws("q", &format!("a=p,{COLUMN}"));

    // Every pixel of it, over the session, and moved around.
    t.draws("\r", &format!("a=d,d=i,{COLUMN}"));
    t.draws("", &format!("a=t,f=100,t=d,{BIG}"));
    let (x, _, at) = t.draws("", &format!("a=p,{BIG}"));
    assert!(x < 10 && at.contains(",x=0,y=0,"), "{x} {at:?}");
    t.sees(&["After · full size · 3000×1000", "esc back"]);
    let (_, _, at) = t.draws("\x1b[C", &format!("a=p,{BIG}"));
    assert!(at.contains(",x=80,y=0,"), "{at:?}");
    let (_, _, at) = t.draws("j", &format!("a=p,{BIG}"));
    assert!(at.contains(",x=80,y=80,"), "{at:?}");
    // What the actions key opens is over it.
    t.draws("\x1c", &format!("a=d,d=i,{BIG}"));
    t.sees(&["its docs and files, beside it"]);
    t.draws(ESC, &format!("a=p,{BIG}"));
    // One draw does both, the column's first.
    let (back, gone) = (format!("a=p,{COLUMN}"), format!("a=d,d=i,{BIG}"));
    t.draws_all(ESC, &[&back, &gone]);
    // Gone from the terminal, back on the list.
    t.draws(ESC, &format!("a=d,d=I,{COLUMN}"));
    t.sees(&["picture After"]);
}

#[test]
fn it_goes_with_its_tab_and_fits_a_new_size() {
    let mut t = Tui::open_as("fits", SIZE, OVER_SSH, |s| {
        shows(s);
        s.valk(&[
            "new",
            "--name",
            "other",
            "--",
            "sh",
            "-c",
            "echo other here; exec cat",
        ]);
    });
    t.watch(SIZE, true);
    listed(&t);
    t.draws("\r", &format!("a=p,{COLUMN}"));
    // Another tab clears every picture; coming back draws it again.
    t.draws("\x1b2", "a=d,d=A");
    t.sees(&["other here"]);
    t.draws("\x1b1", &format!("a=p,{COLUMN}"));
    let (_, _, wide) = t.draws("?", &format!("d=i,{COLUMN}"));
    assert!(!wide.is_empty());
    t.keys("q");
    t.resize(110, 30);
    let (x, _, _) = t.draws("", &format!("a=t,f=100,t=d,{COLUMN}"));
    assert!(x < 110);
    t.sees(&["3000×1000"]);
}

#[test]
fn a_terminal_that_draws_none_says_where_to_open_it() {
    let mut t = Tui::open_as("none", SIZE, OVER_SSH, shows);
    t.watch(SIZE, false);
    listed(&t);
    let on = t.press(
        "\r",
        &["this terminal can't draw pictures: open it on the web or phone"],
    );
    assert!(on.contains("picture After"), "still on the list: {on}");
    // A page never can.
    t.press(
        "j\r",
        &["a terminal can't show a page: open it on the web or phone"],
    );
}

/// `--remote box` gets to the other tests' daemon.
fn reached(s: &Setup) {
    // `ssh box valk bridge`, box being where the other tests' daemon is.
    s.program("valk", &format!("exec {BIN} \"$@\"\n"));
    let on = s.dir.join(ON);
    s.program(
        "ssh",
        &format!(
            "for last; do :; done\nexport VALK_SOCKET={}\nexec sh -c \"$last\"\n",
            on.display()
        ),
    );
}

#[test]
fn one_from_another_machine_is_drawn_here() {
    let mut t = Tui::open_as("far", SIZE, "DISPLAY=:9|--remote box", |s| {
        shows(s);
        reached(s);
    });
    t.watch(SIZE, true);
    listed(&t);
    t.draws("\r", &format!("a=t,f=100,t=d,{COLUMN}"));
    t.draws("", &format!("a=p,{COLUMN}"));
    t.sees(&["After picture · <1m · 3000×1000"]);
}

/// An item whose mockup waits: two pictures, and a page nothing here can open.
const PAGE: &str = "https://shop.example/preview/track";
fn mockup(s: &Setup) {
    shows(s);
    std::fs::copy(s.repo.join("after.png"), s.repo.join("phone.png")).unwrap();
    s.valk(&["todo", "add", "Track an order"]);
    let images = ["--image", "desktop=after.png", "--image", "phone=phone.png"];
    let step = ["todo", "step", "mockup", "-i", "1", "--link", PAGE];
    s.valk(&[&step[..], &images[..]].concat());
}

/// On the item, taken into the backlog, so that its mockup is what `a` is for.
fn on_item(t: &Tui) {
    t.press("gb", &["to accept 1"]);
    t.press("a", &["ready 1", "Mockup to approve"]);
    // Its steps are read again on a key (backlog #814).
    t.press("j", &["link https://"]);
}

#[test]
fn over_ssh_v_draws_a_waiting_mockup_and_a_approves_it_once_all_was_seen() {
    let mut t = Tui::open_as("mockup", SIZE, OVER_SSH, mockup);
    t.watch(SIZE, true);
    on_item(&t);
    t.sees(&[
        "v draws them here, then a can approve",
        PAGE,
        "can't open over SSH: open it yourself",
    ]);
    t.press("a", &["look at it first: v opens it"]);
    t.draws("v", &format!("a=t,f=100,t=d,{COLUMN}"));
    t.draws("", &format!("a=p,{COLUMN}"));
    t.sees(&["desktop · 1 of 2", "↩ full size", "esc back", "? keys ╯"]);
    // Nothing of it lies over the keys popup.
    t.draws("?", &format!("a=d,d=i,{COLUMN}"));
    t.sees(&["next, previous"]);
    t.draws("q", &format!("a=p,{COLUMN}"));
    // Every pixel of it, moved around, then back.
    t.draws("\r", &format!("a=p,{BIG}"));
    t.sees(&["desktop · 1 of 2 · full size · 3000×1000"]);
    let (_, _, at) = t.draws("j", &format!("a=p,{BIG}"));
    assert!(at.contains(",x=0,y=80,"), "{at:?}");
    t.draws(ESC, &format!("a=p,{COLUMN}"));
    // One of two isn't all of it.
    t.draws(ESC, &format!("a=d,d=I,{COLUMN}"));
    t.sees(&["1 of 2 pictures seen"]);
    t.press("a", &["look at it first: v opens it"]);

    t.draws("v", &format!("a=p,{COLUMN}"));
    t.draws("j", &format!("a=p,{COLUMN}"));
    t.sees(&["phone · 2 of 2"]);
    t.draws(ESC, &format!("a=d,d=I,{COLUMN}"));
    t.sees(&["· seen", "a approves what you saw", "✓ phone", PAGE]);
    t.press("a", &["#1 mockup approved"]);
}

#[test]
fn over_ssh_a_mockup_that_is_only_a_link_is_read_on_the_item() {
    let t = Tui::open_as("link", SIZE, OVER_SSH, |s| {
        s.valk(&["todo", "add", "Track an order"]);
        s.valk(&["todo", "step", "mockup", "-i", "1", "--link", PAGE]);
    });
    on_item(&t);
    t.sees(&[PAGE, "can't open over SSH: open it yourself"]);
    t.press("a", &["#1 mockup approved"]);
}

#[test]
fn a_terminal_that_draws_none_leaves_a_mockup_for_the_web_or_phone() {
    let mut t = Tui::open_as("nomock", SIZE, OVER_SSH, mockup);
    t.watch(SIZE, false);
    on_item(&t);
    t.press(
        "v",
        &["this terminal can't draw pictures: approve it in the web app or on your phone"],
    );
    t.press("a", &["look at it first: v opens it"]);
}

/// From another machine the pictures are drawn here, and the page opens in the browser.
#[test]
fn a_mockup_from_another_machine_is_drawn_here() {
    let mut t = Tui::open_as("farmock", SIZE, "DISPLAY=:9|--remote box", |s| {
        mockup(s);
        reached(s);
        s.program(
            "xdg-open",
            "echo \"$@\" >> \"$(dirname \"$0\")/../opened\"\n",
        );
    });
    t.watch(SIZE, true);
    on_item(&t);
    t.draws("v", &format!("a=p,{COLUMN}"));
    t.sees(&["desktop · 1 of 2"]);
    let opened = std::fs::read_to_string(t.on.dir.join("opened")).unwrap();
    assert_eq!(opened.trim(), PAGE);
}

const GH: &str = r#"case "$2" in
  user) echo me;;
  view)
    case "$*" in
      *title*) echo '{"title":"Track an order","headRefOid":"aaa"}';;
      *) echo '{"state":"OPEN","url":"https://github.com/o/r/pull/7","mergeable":"MERGEABLE",
          "baseRefName":"main","headRefOid":"aaa","author":{"login":"me"},
          "statusCheckRollup":[{"conclusion":"SUCCESS","name":"ci"}]}';;
    esac;;
  diff) printf '%s\n' 'diff --git a/src/lib.rs b/src/lib.rs' '--- a/src/lib.rs' \
      '+++ b/src/lib.rs' '@@ -1 +1,2 @@' ' // lib' '+// more';;
  *) exit 1;;
esac
"#;

#[test]
fn over_ssh_a_review_runs_picture_is_drawn_over_its_proof() {
    let mut t = Tui::open_as("proof", SIZE, OVER_SSH, |s| {
        s.program("gh", GH);
        s.git(&["checkout", "-q", "-b", "feat/track"]);
        shows(s);
        s.program(
            "worker/claude",
            &format!(
                "{}printf '%s\\n' '{PROMPT}' | {BIN} hook claude\n\
                 {BIN} todo add --take 'Track an order' --body 'Done when:\n- the link opens' \
                 --branch feat/track --pr https://github.com/o/r/pull/7\n\
                 until [ -e after.png ]; do sleep 0.05; done\n\
                 {BIN} todo step screenshots --image after=after.png --proves 'the link opens'\n\
                 {BIN} wrap --done 'Built it' --you 'merge PR #7' --stage your-review\n\
                 printf '%s\\n' '{DONE}' | {BIN} hook claude\nexec cat\n",
                tui::listed()
            ),
        );
        let worker = s.dir.join("bin/worker/claude");
        s.valk(&["new", "--name", "worker", "--", worker.to_str().unwrap()]);
    });
    t.watch(SIZE, true);
    t.sees(&["● merge PR #7", "↩ review run"]);
    t.press("gi\r", &["review run 1 of 1", "p shows the proof"]);
    t.press("p", &["the link opens", "after"]);
    t.draws("\r", &format!("a=t,f=100,t=d,{COLUMN}"));
    t.draws("", &format!("a=p,{COLUMN}"));
    t.sees(&["after · PR #7", "esc back to the proof"]);
    t.draws("\r", &format!("a=p,{BIG}"));
    t.sees(&["after · PR #7 · full size · 3000×1000"]);
    t.draws(ESC, &format!("a=p,{COLUMN}"));
    t.draws(ESC, &format!("a=d,d=I,{COLUMN}"));
    t.sees(&["review run 1 of 1", "the link opens"]);
}
