//! Pushes that couldn't reach their push service (this machine just woke and has
//! no network yet) are sent again a few times (backlog #709). That happens apart
//! from the watching, which goes on meanwhile, so a push waiting here is kept in
//! step with what came after it: it never replaces a newer one, closes one, or
//! asks for what was dealt with since.

use crate::App;
use crate::auth::Subscription;
use crate::notify::{self, Delivery, Note};
use std::sync::Arc;
use std::time::Duration;

/// How long to wait before each new try: a laptop's network is mostly back
/// within seconds of its waking, a slow one within a minute or two.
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

/// Pushes `note` to every subscribed device, and again later to those whose push
/// service couldn't be reached. What it gives is how the first try went.
pub(crate) async fn push(app: &Arc<App>, note: &Note) -> Delivery {
    app.resend.lock().unwrap().newer(note);
    let delivery = notify::send(app, note, None).await;
    if !delivery.unreached.is_empty() {
        let id = app.resend.lock().unwrap().add(note.clone());
        tokio::spawn(again(app.clone(), id, delivery.unreached.clone()));
    }
    delivery
}

/// Sends the waiting push `id` to `subs` until each push service has answered.
async fn again(app: Arc<App>, id: u64, mut subs: Vec<Subscription>) {
    for wait in WAITS {
        tokio::time::sleep(wait).await;
        let Some(mut note) = app.resend.lock().unwrap().get(id) else {
            return;
        };
        note.badge = app.badge_now();
        // Unpaired or turned off meanwhile: nothing for it.
        let subscribed = app.store.subscriptions();
        subs.retain(|s| subscribed.contains(s));
        let d = notify::send_to(&app, &note, subs).await;
        tracing::info!(
            tag = note.tag,
            sent = d.sent,
            of = d.subscribed,
            "pushed again"
        );
        subs = d.unreached;
        if subs.is_empty() {
            break;
        }
    }
    app.resend.lock().unwrap().remove(id);
    if !subs.is_empty() {
        tracing::warn!(
            devices = subs.len(),
            "gave up on a push: its push service couldn't be reached"
        );
    }
}
