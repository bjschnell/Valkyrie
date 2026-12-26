//! Following a transcript for a browser: as it grows, is written over, moves,
//! or isn't there.

use super::tests::kinds;
use super::*;
use crate::bridge_tests::Daemon;
use crate::tests::test_app;
use std::io::Write;
use std::sync::{Arc, Mutex};
use valkyrie_proto::{Reply, SessionInfo};

/// A daemon whose session 1 has its transcript where `chat` says.
struct World {
    dir: PathBuf,
    app: crate::App,
    daemon: Daemon,
    chat: Arc<Mutex<Option<PathBuf>>>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl World {
    fn new(name: &str) -> World {
        let app = test_app(name);
        let dir = std::env::temp_dir().join(format!("valk-follow-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let chat = Arc::new(Mutex::new(Some(dir.join("a.jsonl"))));
        let at = chat.clone();
        let daemon = Daemon::start(&app, Vec::new(), move |m| {
            let chat = at.lock().unwrap().clone();
            match m["t"].as_str() {
                Some("list") => Some(Reply::Sessions {
                    sessions: vec![session(chat)],
                    layouts: Default::default(),
                }),
                Some("past_chat") => Some(Reply::PastChat {
                    transcript: chat,
                    cwd: Some("/w/app".into()),
                }),
                _ => None,
            }
        });
        World {
            dir,
            app,
            daemon,
            chat,
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("a.jsonl")
    }

    fn follow(&self, session: SessionId) -> Followed {
        let (tx, rx) = mpsc::channel(16);
        let task = tokio::spawn(follow(self.app.socket.clone(), session, tx));
        Followed { rx, task }
    }

    async fn past(&self) -> ChatUpdate {
        let (tx, mut rx) = mpsc::channel(1);
        follow_past(self.app.socket.clone(), "17-3".into(), tx).await;
        rx.recv().await.unwrap()
    }
}

fn session(chat: Option<PathBuf>) -> SessionInfo {
    let mut info: SessionInfo = serde_json::from_value(json!({
        "id": 1, "name": "one", "command": ["claude"], "cwd": "/w/app", "pid": null,
        "created_unix": 0, "title": null, "clients": 0, "exited": null,
    }))
    .unwrap();
    info.chat = chat;
    info
}

/// What a browser following a chat is sent.
struct Followed {
    rx: mpsc::Receiver<ChatUpdate>,
    task: tokio::task::JoinHandle<()>,
}

impl Followed {
    async fn next(&mut self) -> ChatUpdate {
        let next = tokio::time::timeout(Duration::from_secs(10), self.rx.recv());
        next.await.expect("an update in time").expect("still on")
    }
}

/// A line of Claude's, saying `n`.
fn said(n: usize) -> String {
    let line = json!({"type": "assistant", "uuid": n.to_string(),
        "message": {"content": [{"type": "text", "text": n.to_string()}]}});
    format!("{line}\n")
}

fn add(path: &Path, lines: &str) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(lines.as_bytes()).unwrap();
}

#[tokio::test]
async fn a_chat_is_sent_whole_then_as_it_grows() {
    let w = World::new("grows");
    std::fs::write(w.path(), said(1) + &said(2)).unwrap();
    let mut f = w.follow(1);
    let first = f.next().await;
    assert_eq!(kinds(&first.items), ["say 1", "say 2"]);
    assert!(first.reset && !first.more && !first.missing && !first.gone);

    add(&w.path(), &said(3));
    let next = f.next().await;
    assert_eq!(kinds(&next.items), ["say 3"]);
    assert!(!next.reset, "added to what the browser has");

    // Closed by the browser, it stops at the next line there is to send.
    drop(f.rx);
    add(&w.path(), &said(4));
    let end = tokio::time::timeout(Duration::from_secs(10), f.task).await;
    end.expect("ends").unwrap();
}

/// Written over in place, or replaced by a new file under its name: the browser
/// gets what's there now, not the old chat with nothing more added.
#[tokio::test]
async fn a_chat_written_over_is_sent_again() {
    let w = World::new("over");
    std::fs::write(w.path(), said(1) + &said(2)).unwrap();
    let mut f = w.follow(1);
    assert_eq!(kinds(&f.next().await.items), ["say 1", "say 2"]);

    std::fs::write(w.path(), said(3)).unwrap();
    let cut = f.next().await;
    assert_eq!((cut.reset, kinds(&cut.items)), (true, vec!["say 3".into()]));

    let new = w.dir.join("new");
    std::fs::write(&new, said(4) + &said(5) + &said(6)).unwrap();
    std::fs::rename(&new, w.path()).unwrap();
    let replaced = f.next().await;
    assert_eq!(kinds(&replaced.items), ["say 4", "say 5", "say 6"]);
    assert!(replaced.reset);
}

#[tokio::test]
async fn a_chat_not_there_yet_is_missing_then_opens() {
    let w = World::new("later");
    let mut f = w.follow(1);
    let none = f.next().await;
    assert!(none.missing && none.reset && none.items.is_empty());
    // Said once, not at each look.
    let relook = POLL * (RELOOK_EVERY + 1);
    let again = tokio::time::timeout(relook, f.rx.recv()).await;
    assert!(again.is_err(), "{again:?}");
    std::fs::write(w.path(), said(1)).unwrap();
    let here = f.next().await;
    assert_eq!(
        (here.missing, kinds(&here.items)),
        (false, vec!["say 1".into()])
    );
}

/// `/clear` starts another file.
#[tokio::test]
async fn a_chat_that_moves_is_followed_there() {
    let w = World::new("moves");
    std::fs::write(w.path(), said(1)).unwrap();
    let mut f = w.follow(1);
    assert_eq!(kinds(&f.next().await.items), ["say 1"]);
    let b = w.dir.join("b.jsonl");
    std::fs::write(&b, said(2)).unwrap();
    *w.chat.lock().unwrap() = Some(b);
    let moved = f.next().await;
    assert_eq!(
        (moved.reset, kinds(&moved.items)),
        (true, vec!["say 2".into()])
    );
}

#[tokio::test]
async fn a_long_chat_opens_at_its_newest() {
    let w = World::new("long");
    let lines: String = (0..INITIAL_ITEMS + 3).map(said).collect();
    std::fs::write(w.path(), lines).unwrap();
    for update in [w.follow(1).next().await, w.past().await] {
        assert!(update.more && update.reset);
        assert_eq!(update.items.len(), INITIAL_ITEMS);
        assert_eq!(kinds(&update.items[..1]), ["say 3"]);
    }
}

/// The daemon away when a chat is opened: it's tried again, not given up on.
#[tokio::test]
async fn a_daemon_that_comes_back_is_asked_again() {
    let mut w = World::new("back");
    std::fs::write(w.path(), said(1)).unwrap();
    std::fs::remove_file(&w.app.socket).unwrap();
    let mut f = w.follow(1);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let at = w.chat.lock().unwrap().clone();
    w.daemon = Daemon::start(&w.app, Vec::new(), move |m| {
        (m["t"] == "list").then(|| Reply::Sessions {
            sessions: vec![session(at.clone())],
            layouts: Default::default(),
        })
    });
    assert_eq!(kinds(&f.next().await.items), ["say 1"]);
}

#[tokio::test]
async fn an_ended_chat_is_sent_once_or_said_to_be_missing() {
    let w = World::new("past");
    let gone = w.past().await;
    assert!(gone.missing && gone.reset && gone.items.is_empty());
    assert_eq!((gone.session, gone.past.as_deref()), (0, Some("17-3")));
    std::fs::write(w.path(), said(1)).unwrap();
    let sent = w.past().await;
    assert_eq!(
        (sent.missing, kinds(&sent.items)),
        (false, vec!["say 1".into()])
    );
    assert_eq!((sent.more, sent.past.as_deref()), (false, Some("17-3")));
    assert_eq!(w.daemon.got("past_chat")[0]["key"], "17-3");
    // No daemon to ask.
    std::fs::remove_file(&w.app.socket).unwrap();
    assert!(w.past().await.missing);
}

#[test]
fn a_deleted_transcript_isnt_a_replaced_one() {
    let dir = std::env::temp_dir().join(format!("valk-follow-gone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.jsonl");
    std::fs::write(&path, said(1)).unwrap();
    let mut tail = Tail::open(&path, "").unwrap();
    tail.read_all().unwrap();
    assert!(!tail.replaced(&path));
    add(&path, &said(2));
    assert!(!tail.replaced(&path), "grown, it's the same one");
    std::fs::remove_file(&path).unwrap();
    assert!(!tail.replaced(&path), "the browser keeps what it has");
    std::fs::write(&path, said(1) + &said(2) + &said(3)).unwrap();
    assert!(tail.replaced(&path));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Transcripts reach tens of MB: only the end is read, from its first whole line.
#[test]
fn a_huge_transcript_is_read_from_near_its_end() {
    let dir = std::env::temp_dir().join(format!("valk-follow-huge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.jsonl");
    // Cut in its padding, what's left of this line would still read as one.
    let cut = " ".repeat(INITIAL_BYTES as usize) + &said(9);
    std::fs::write(&path, said(1) + &cut + &said(2)).unwrap();
    let mut tail = Tail::open(&path, "").unwrap();
    assert!(tail.start > 0);
    assert_eq!(kinds(&tail.read_all().unwrap()), ["say 2"]);

    // A line too long to keep, a pasted image say, is skipped as it's written.
    let long = "x".repeat(MAX_LINE + READ_CHUNK);
    add(&path, &long);
    assert_eq!(tail.read_all().unwrap(), []);
    assert!(tail.partial.is_empty(), "nothing of it is kept");
    add(&path, &format!("{long}\n{}", said(3)));
    assert_eq!(kinds(&tail.read_all().unwrap()), ["say 3"]);
    std::fs::remove_dir_all(&dir).unwrap();
}
