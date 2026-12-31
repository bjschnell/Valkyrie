//! A session's pictures in the TUI (backlog #771): drawn over SSH and from another
//! machine, and what a terminal that draws none gets. The terminal is a daemon's
//! session, so what a test reads is what the TUI handed it.
#![cfg(target_os = "linux")]

mod common;
#[path = "common/tui.rs"]
mod tui;

use tui::{BIN, ON, Setup, Tui};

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
    t.draws(ESC, &format!("a=d,d=i,{BIG}"));
    t.draws("", &format!("a=p,{COLUMN}"));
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

#[test]
fn one_from_another_machine_is_drawn_here() {
    let mut t = Tui::open_as("far", SIZE, "DISPLAY=:9|--remote box", |s| {
        shows(s);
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
    });
    t.watch(SIZE, true);
    listed(&t);
    t.draws("\r", &format!("a=t,f=100,t=d,{COLUMN}"));
    t.draws("", &format!("a=p,{COLUMN}"));
    t.sees(&["After picture · <1m · 3000×1000"]);
}
