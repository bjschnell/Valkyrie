//! The user's other machines as this TUI sees them (ADR-0026 §4-5, backlog
//! #532): each of `hosts`, followed read-only over the watch link home holds
//! for it. `valk` does the following (`on_follow_hosts`) and this keeps the
//! latest of what each host said. The TUI never sees a link's token, and a
//! host is changed over `valk --remote` only.
//!
//! Jobs reads it while its page is open. A list that needs more of a host (its
//! queue, decisions, proposals: #541) keeps that push in [`Host::take`] too:
//! every push a queue watcher gets comes through here.

use tokio::sync::mpsc::UnboundedReceiver;
use valkyrie_proto::{HostNews, HostSaid, JobView, PROTOCOL, ServerMsg};

/// How a host's link stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum Link {
    /// Nothing said yet.
    #[default]
    Asking,
    Linked,
    /// Home holds no watch link for it.
    NotLinked,
    /// It no longer takes home's link.
    Refused,
    /// It speaks this other protocol.
    Outdated(u32),
    /// Not reached, and why.
    Away(String),
}

/// One of `hosts`, and the latest it said. Nothing outlasts its link: a host
/// that's gone shows as gone, not as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Host {
    /// As `hosts` holds it: a name, maybe with `:port`.
    pub entry: String,
    pub link: Link,
    /// Its jobs; none until it says.
    pub jobs: Option<Vec<JobView>>,
}

impl Host {
    pub(crate) fn new(entry: String) -> Self {
        Self {
            entry,
            ..Self::default()
        }
    }

    /// Its machine name, without the port.
    pub(crate) fn name(&self) -> &str {
        crate::connections::name(&self.entry)
    }

    fn take(&mut self, said: HostSaid) {
        let link = match said {
            HostSaid::Push(msg) => {
                if let ServerMsg::Jobs { jobs, .. } = *msg {
                    self.jobs = Some(jobs);
                }
                return;
            }
            HostSaid::Linked => Link::Linked,
            HostSaid::NotLinked => Link::NotLinked,
            HostSaid::Refused => Link::Refused,
            HostSaid::Outdated(theirs) => Link::Outdated(theirs),
            HostSaid::Away(why) => Link::Away(why),
        };
        *self = Self {
            link,
            ..Self::new(std::mem::take(&mut self.entry))
        };
    }

    /// Why there's nothing of it to list, in a line.
    pub(crate) fn why(&self) -> String {
        match &self.link {
            Link::Asking => "checking…".into(),
            Link::Linked => "connected".into(),
            Link::NotLinked => "not linked: turn on its pushes in the web app".into(),
            Link::Refused => "refused home's link: turn its pushes on again in the web app".into(),
            Link::Outdated(theirs) => {
                format!("outdated: it speaks protocol {theirs}, this app {PROTOCOL}; upgrade one")
            }
            Link::Away(why) => format!("unreachable: {why}"),
        }
    }
}

/// Every host followed. Dropping it stops the following.
#[derive(Debug, Default)]
pub(crate) struct Far {
    pub hosts: Vec<Host>,
    news: Option<UnboundedReceiver<HostNews>>,
}

impl Far {
    /// Starts following `entries`, if this program can.
    pub(crate) fn follow(entries: Vec<String>, how: Option<crate::FollowHosts>) -> Self {
        Self {
            hosts: entries.iter().cloned().map(Host::new).collect(),
            news: how.map(|follow| follow(entries)),
        }
    }

    /// The next news; never, once there's none to come. Cancel-safe.
    pub(crate) async fn next(&mut self) -> HostNews {
        if let Some(news) = &mut self.news {
            if let Some(news) = news.recv().await {
                return news;
            }
            self.news = None;
        }
        std::future::pending().await
    }

    pub(crate) fn take(&mut self, news: HostNews) {
        if let Some(h) = self.hosts.iter_mut().find(|h| h.entry == news.entry) {
            h.take(news.said);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news(entry: &str, said: HostSaid) -> HostNews {
        HostNews {
            entry: entry.into(),
            said,
        }
    }

    /// A host's jobs go with its link: one that went away shows none of what
    /// it last said, and comes back with what it says next.
    #[test]
    fn a_host_that_goes_away_takes_its_jobs_with_it() {
        let mut far = Far::follow(vec!["box:7900".into(), "lap".into()], None);
        let jobs = || {
            HostSaid::Push(Box::new(ServerMsg::Jobs {
                jobs: Vec::new(),
                proposals: Vec::new(),
            }))
        };
        far.take(news("box:7900", HostSaid::Linked));
        far.take(news("box:7900", jobs()));
        assert_eq!(far.hosts[0].jobs, Some(Vec::new()));
        assert_eq!(far.hosts[0].name(), "box");
        assert_eq!(far.hosts[1].link, Link::Asking);
        far.take(news("box:7900", HostSaid::Away("asleep".into())));
        assert_eq!(far.hosts[0].jobs, None);
        assert_eq!(far.hosts[0].entry, "box:7900");
        assert_eq!(far.hosts[0].why(), "unreachable: asleep");
        // One that isn't listed is nobody's.
        far.take(news("other", jobs()));
        assert_eq!(far.hosts.len(), 2);
    }
}
