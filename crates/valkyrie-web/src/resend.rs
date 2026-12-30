//! Pushes that couldn't reach their push service (this machine just woke and has
//! no network yet), or that it turned away for now (429, 5xx), are sent again a
//! few times (backlog #709, #717). That happens apart from the watching, which
//! goes on meanwhile, so a push waiting here is kept in step with what came after
//! it: it never replaces a newer one, closes one, or asks for what was dealt with
//! since.

use crate::App;
use crate::notify::{self, Delivery, Held, Note};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long to wait before each new try: a laptop's network is mostly back
/// within seconds of its waking, a slow one within a minute or two. A push service
/// that asks for longer gets it.
const WAITS: [Duration; 3] = if cfg!(test) {
    [Duration::from_millis(50); 3]
} else {
    [
        Duration::from_secs(5),
        Duration::from_secs(30),
        Duration::from_secs(120),
    ]
};

/// The pushes waiting to be sent again.
#[derive(Default)]
pub(crate) struct Waiting {
    last_id: u64,
    notes: Vec<(u64, Note)>,
}

impl Waiting {
    fn add(&mut self, note: Note) -> u64 {
        self.last_id += 1;
        self.notes.push((self.last_id, note));
        self.last_id
    }

    fn get(&self, id: u64) -> Option<Note> {
        let (_, note) = self.notes.iter().find(|(i, _)| *i == id)?;
        Some(note.clone())
    }

    fn remove(&mut self, id: u64) {
        self.notes.retain(|(i, _)| *i != id);
    }

    /// Drops those tagged with one of `tags`: dealt with since.
    pub(crate) fn dealt_with(&mut self, tags: &[String]) {
        self.notes.retain(|(_, n)| !tags.contains(&n.tag));
    }

    /// `note` is about to be pushed: it replaces what has its tag and closes what
    /// it clears, and nothing sent after it may close it.
    fn newer(&mut self, note: &Note) {
        self.notes.retain(|(_, n)| n.tag != note.tag);
        self.dealt_with(&note.clear);
        for (_, n) in &mut self.notes {
            n.clear.retain(|t| *t != note.tag);
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn notes(&self) -> Vec<Note> {
        self.notes.iter().map(|(_, n)| n.clone()).collect()
    }
}

/// Pushes `note` to every subscribed device, and again later to those it didn't
/// reach but may yet. What it gives is how the first try went.
pub(crate) async fn push(app: &Arc<App>, note: &Note) -> Delivery {
    app.resend.lock().unwrap().newer(note);
    let mut delivery = notify::send_to(app, note, app.store.subscriptions()).await;
    // Each waits by itself: one push service may ask for longer than another.
    for held in delivery.held.drain(..) {
        let id = app.resend.lock().unwrap().add(note.clone());
        tokio::spawn(again(app.clone(), id, held, note.ttl()));
    }
    delivery
}

/// Sends the waiting push `id` to one device until its push service takes it or
/// refuses it for good, for as long as it's worth delivering.
async fn again(app: Arc<App>, id: u64, mut held: Held, ttl: Duration) {
    let began = Instant::now();
    for wait in WAITS {
        let wait = wait.max(held.after);
        if began.elapsed().saturating_add(wait) > ttl {
            break;
        }
        tokio::time::sleep(wait).await;
        let Some(mut note) = app.resend.lock().unwrap().get(id) else {
            return;
        };
        note.badge = app.badge_now();
        // Unpaired or turned off meanwhile: nothing for it.
        let mut subs = app.store.subscriptions();
        subs.retain(|s| *s == held.sub);
        let mut d = notify::send_to(&app, &note, subs).await;
        tracing::info!(
            tag = note.tag,
            sent = d.sent,
            of = d.subscribed,
            "pushed again"
        );
        match d.held.pop() {
            Some(still) => held = still,
            None => {
                app.resend.lock().unwrap().remove(id);
                return;
            }
        }
    }
    app.resend.lock().unwrap().remove(id);
    held.give_up(&app);
    let why = held.refused.as_deref();
    tracing::warn!(
        "gave up on a push: {}",
        why.unwrap_or("its push service couldn't be reached")
    );
}
