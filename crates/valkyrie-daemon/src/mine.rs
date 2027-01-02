//! The user's own open pull requests, all from one GitHub search for each host (backlog
//! #800): their checks, whether they merge, and their review, in one request however
//! many are open. The PR poll searches at the start of a pass, and what reads a pull
//! request in it (`ship_merged_prs`, `watch_branches`) is answered from that. `gh pr
//! view` is left for the ones the search doesn't have: merged or closed since, or
//! somebody else's.

use crate::Registry;
use crate::lock::Locked;
use crate::work::{self, Checks, Pr, PrLookup};
use crate::worktree::{default_branch, git_raw};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use valkyrie_context::project;
use valkyrie_proto::{Approval, ItemStatus, PrApproval};

/// Thirty pull requests with ten checks each took 2.3 s.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Where a repository's pull requests are when its remotes don't name a host: none,
/// or an alias from `~/.ssh/config`.
const GITHUB: &str = "github.com";
/// Pages of 50 one search reads, at most.
const PAGES: usize = 6;

const QUERY: &str = "query($q:String!,$after:String){viewer{login} \
search(query:$q,type:ISSUE,first:50,after:$after){pageInfo{hasNextPage endCursor} \
nodes{... on PullRequest{url state isDraft mergeable reviewDecision headRefName headRefOid \
baseRefName repository{nameWithOwner} headRepository{nameWithOwner} mergeCommit{oid} \
author{login} reviewRequests(first:20){nodes{requestedReviewer{... on User{login} \
... on Mannequin{login} ... on Bot{login} ... on Team{combinedSlug}}}} \
latestOpinionatedReviews(first:20){nodes{state}} \
commits(last:1){nodes{commit{statusCheckRollup{contexts(first:100){pageInfo{hasNextPage} \
nodes{... on CheckRun{name status conclusion startedAt completedAt detailsUrl \
checkSuite{workflowRun{workflow{name}}}} \
... on StatusContext{context state targetUrl createdAt}}}}}}}}}}}";

/// One of the user's pull requests, as the search read it.
#[derive(Debug, Clone)]
pub(crate) struct Found {
    pub url: String,
    pub branch: String,
    pub pr: Pr,
    pub checks: Option<Checks>,
    pub approval: PrApproval,
    /// The repositories Valkyrie knows it's from, by their main worktree's root. None:
    /// it isn't listed.
    pub projects: Vec<PathBuf>,
}

/// What `gh pr view` said of a pull request the search doesn't have.
#[derive(Debug, Clone)]
struct View {
    at: Instant,
    pr: Pr,
    checks: Option<Checks>,
}

/// A host's answer: who the user is there, and their open pull requests.
#[derive(Debug, Default, Clone)]
struct Answer {
    login: String,
    found: Vec<Found>,
}

/// The last search, and what was asked beside it.
#[derive(Debug, Default)]
pub(crate) struct Mine {
    /// By host; `None`: this pass couldn't search it.
    hosts: BTreeMap<String, Option<Answer>>,
    /// The host each known repository's pull requests are on.
    on: HashMap<PathBuf, String>,
    /// What searches found open, by URL with its repositories and branch, until `gh
    /// pr view` says what became of one that left.
    open: HashMap<String, (Vec<PathBuf>, String)>,
    /// By the directory's repository and what was asked: a URL or a branch.
    views: HashMap<(PathBuf, String), View>,
}

/// How to answer a lookup.
#[derive(Debug)]
enum Known {
    Read(Pr),
    /// Ask `gh pr view`.
    Ask,
}

impl Mine {
    fn all(&self) -> impl Iterator<Item = &Found> {
        self.hosts.values().flatten().flat_map(|a| &a.found)
    }

    pub(crate) fn get(&self, url: &str) -> Option<&Found> {
        self.all().find(|f| f.url == url)
    }

    /// The newest of the user's pull requests from `branch` of `root`.
    pub(crate) fn on_branch(&self, root: &Path, branch: &str) -> Option<&Found> {
        self.all()
            .filter(|f| f.branch == branch && f.projects.iter().any(|p| p == root))
            .max_by_key(|f| crate::watching::number(&f.url))
    }

    /// Those to list: in a repository Valkyrie knows.
    pub(crate) fn listed(&self) -> Vec<Found> {
        self.all()
            .filter(|f| !f.projects.is_empty())
            .cloned()
            .collect()
    }

    /// How far the checks of `url` are, as last read.
    pub(crate) fn checks(&self, url: &str) -> Option<Checks> {
        let viewed = || self.views.values().filter(|v| v.pr.url() == Some(url));
        match self.get(url) {
            Some(f) => f.checks,
            None => viewed().max_by_key(|v| v.at)?.checks,
        }
    }

    /// Whether `author` of `url` is somebody else, as far as the search can tell.
    pub(crate) fn theirs(&self, url: &str, author: &str) -> bool {
        let me = host_of(url)
            .and_then(|h| self.hosts.get(&h)?.as_ref())
            .map_or("", |a| a.login.as_str());
        !author.is_empty() && !me.is_empty() && !author.eq_ignore_ascii_case(me)
    }

    /// The user merged one: what was asked before says nothing now.
    pub(crate) fn forget_views(&mut self) {
        self.views.clear();
    }

    fn searched(
        &mut self,
        on: HashMap<PathBuf, String>,
        hosts: BTreeMap<String, Option<Answer>>,
        ttl: Duration,
    ) {
        (self.on, self.hosts) = (on, hosts);
        self.views.retain(|_, v| v.at.elapsed() < ttl);
        let found: Vec<_> = self
            .all()
            .map(|f| (f.url.clone(), (f.projects.clone(), f.branch.clone())))
            .collect();
        self.open.extend(found);
    }

    fn known(&self, root: &Path, which: &str, ttl: Duration) -> Known {
        let by_url = which.contains("://");
        let found = match by_url {
            true => self.get(which),
            false => self.on_branch(root, which),
        };
        if let Some(f) = found {
            return Known::Read(f.pr.clone());
        }
        let host = match by_url {
            true => host_of(which),
            false => self.on.get(root).cloned(),
        };
        // The search failed: what was read last stays, marked unread.
        if host.is_some_and(|h| matches!(self.hosts.get(&h), Some(None))) {
            return Known::Read(Pr::Unknown);
        }
        let left = match by_url {
            true => self.open.contains_key(which),
            false => self
                .open
                .values()
                .any(|(roots, b)| b == which && roots.iter().any(|r| r == root)),
        };
        match self.views.get(&(root.to_owned(), which.to_owned())) {
            Some(v) if !left && v.at.elapsed() < ttl => Known::Read(v.pr.clone()),
            _ => Known::Ask,
        }
    }

    fn viewed(&mut self, root: &Path, which: &str, pr: &Pr, checks: Option<Checks>) {
        if matches!(pr, Pr::Unknown) {
            return;
        }
        // It's known what became of it.
        self.open.retain(|url, (roots, branch)| {
            Some(url.as_str()) != pr.url() && !(branch == which && roots.iter().any(|r| r == root))
        });
        let view = View {
            at: Instant::now(),
            pr: pr.clone(),
            checks,
        };
        self.views.insert((root.to_owned(), which.to_owned()), view);
    }
}

/// The host in a pull request's URL.
fn host_of(url: &str) -> Option<String> {
    let host = url.split_once("://")?.1.split('/').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// The host and `owner/name`, in lower case, a git remote's URL names. `None` for a
/// path on this machine.
fn remote(url: &str) -> Option<(String, String)> {
    let (host, path) = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => rest.split_once('/')?,
        // `git@host:owner/name`; a colon after a slash is part of a path.
        None => url.split_once(':').filter(|(h, _)| !h.contains('/'))?,
    };
    let host = host.rsplit('@').next()?.split(':').next()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.rsplit('/');
    let (name, owner) = (parts.next()?, parts.next()?);
    // A drive letter: `C:/repos/app`.
    (host.len() > 1 && !name.is_empty() && !owner.is_empty()).then(|| {
        (
            host.to_lowercase(),
            format!("{owner}/{name}").to_lowercase(),
        )
    })
}

/// The remotes of the repository at `root`.
fn remotes(root: &Path) -> Vec<(String, String)> {
    let listed = git_raw(root, &["remote", "-v"]).unwrap_or_default();
    let mut all: Vec<_> = listed
        .lines()
        .filter_map(|l| remote(l.split_whitespace().nth(1)?))
        .collect();
    all.sort();
    all.dedup();
    all
}

/// A remote's host; GitHub for an alias, which has no dot in it.
fn real(host: &str) -> &str {
    if host.contains('.') { host } else { GITHUB }
}

/// A node of the search's answer as `gh pr view --json` has it, for `work::read_pr`.
fn as_viewed(node: &Value) -> Value {
    let contexts = &node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
    let checks: Vec<Value> = contexts["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let mut c = c.clone();
            if c.get("context").is_some() {
                c["startedAt"] = c["createdAt"].clone();
            } else {
                c["workflowName"] = c["checkSuite"]["workflowRun"]["workflow"]["name"].clone();
            }
            c
        })
        .collect();
    let mut v = json!({"statusCheckRollup": checks});
    for key in [
        "state",
        "url",
        "mergeable",
        "baseRefName",
        "headRefOid",
        "mergeCommit",
        "author",
    ] {
        v[key] = node[key].clone();
    }
    v
}

/// Where a pull request's review stands. GitHub gives a verdict only where the
/// repository requires reviews; elsewhere who was asked, then who answered, decide.
fn approval(node: &Value) -> PrApproval {
    let nodes = |v: &Value| v["nodes"].as_array().cloned().unwrap_or_default();
    let asked: Vec<String> = nodes(&node["reviewRequests"])
        .iter()
        .map(|r| {
            let who = &r["requestedReviewer"];
            who["login"]
                .as_str()
                .or(who["combinedSlug"].as_str())
                // GitHub names a team only to those who may see it.
                .unwrap_or("a team")
                .to_owned()
        })
        .collect();
    let reviews = nodes(&node["latestOpinionatedReviews"]);
    let gave = |state: &str| reviews.iter().any(|r| r["state"] == state);
    let state = match node["reviewDecision"].as_str() {
        _ if node["isDraft"] == true => Approval::Draft,
        Some("CHANGES_REQUESTED") => Approval::ChangesRequested,
        Some("APPROVED") => Approval::Approved,
        Some("REVIEW_REQUIRED") => Approval::Waiting,
        _ if !asked.is_empty() => Approval::Waiting,
        _ if gave("CHANGES_REQUESTED") => Approval::ChangesRequested,
        _ if gave("APPROVED") => Approval::Approved,
        _ => Approval::NotNeeded,
    };
    let from = match state {
        Approval::Waiting => asked,
        _ => Vec::new(),
    };
    PrApproval {
        state,
        from,
        required: matches!(
            node["reviewDecision"].as_str(),
            Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED")
        ),
    }
}

/// Every open pull request the user opened on `host`; `None` when `gh` couldn't say.
/// `knows` names the repositories a pull request is from. Blocks.
fn search(host: &str, knows: &dyn Fn(&str) -> Vec<PathBuf>) -> Option<Answer> {
    let dir = std::env::temp_dir();
    let mut answer = Answer::default();
    let mut after: Option<String> = None;
    for _ in 0..PAGES {
        let query = format!("query={QUERY}");
        let mut args = vec!["api", "graphql", "--hostname", host, "-f", &query];
        args.extend(["-f", "q=is:pr is:open author:@me"]);
        let page = after.take().map(|a| format!("after={a}"));
        if let Some(page) = &page {
            args.extend(["-f", page]);
        }
        let v = match crate::supervise::gh_json(&dir, &args, SEARCH_TIMEOUT) {
            Ok(v) if v["data"]["search"]["nodes"].is_array() => v,
            Ok(v) => {
                tracing::debug!(host, errors = %v["errors"], "couldn't search for pull requests");
                return None;
            }
            Err(e) => {
                tracing::debug!(host, "couldn't search for pull requests: {e:#}");
                return None;
            }
        };
        let now = crate::session::now_ms() / 1000;
        let v = &v["data"];
        answer.login = v["viewer"]["login"].as_str().unwrap_or_default().to_owned();
        for node in v["search"]["nodes"].as_array().into_iter().flatten() {
            // One the user may not read comes as null.
            let Some(url) = node["url"].as_str() else {
                continue;
            };
            let mut viewed = as_viewed(node);
            let contexts = &node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
            if contexts["pageInfo"]["hasNextPage"] == true {
                // Past a hundred checks, `gh` reads them all.
                let args = ["pr", "view", url, "--json", "statusCheckRollup"];
                let all = crate::supervise::gh_json(&dir, &args, SEARCH_TIMEOUT).ok()?;
                viewed["statusCheckRollup"] = all["statusCheckRollup"].clone();
            }
            let (pr, checks) = work::read_pr(&viewed, now);
            let mut projects = Vec::new();
            for repo in ["repository", "headRepository"] {
                let name = node[repo]["nameWithOwner"].as_str().unwrap_or_default();
                projects.extend(knows(&name.to_lowercase()));
            }
            projects.sort();
            projects.dedup();
            answer.found.push(Found {
                url: url.to_owned(),
                branch: node["headRefName"].as_str().unwrap_or_default().to_owned(),
                pr,
                checks,
                approval: approval(node),
                projects,
            });
        }
        let next = &v["search"]["pageInfo"];
        if next["hasNextPage"] != true {
            return Some(answer);
        }
        after = next["endCursor"].as_str().map(str::to_owned);
    }
    Some(answer)
}

/// What says a pull request may have changed without asking GitHub: where each known
/// repository's remote branches were last seen (a push from here moves one), and the
/// pull requests items name. Not the default branch, which every fetch moves.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Signs {
    refs: BTreeSet<String>,
    prs: BTreeSet<String>,
}

fn remote_refs(root: &Path) -> Vec<String> {
    let format = "--format=%(objectname) %(refname:lstrip=3)";
    let listed = git_raw(root, &["for-each-ref", format, "refs/remotes"]).unwrap_or_default();
    let main = default_branch(root);
    listed
        .lines()
        .filter(|l| {
            let branch = l.split_once(' ').map(|(_, b)| b);
            branch != Some("HEAD") && branch != main.as_deref()
        })
        .map(|l| format!("{} {l}", root.display()))
        .collect()
}

impl Registry {
    /// The repositories Valkyrie knows, by their main worktree's root: one with an
    /// open backlog item, or a live agent session in it.
    fn pr_repos(&self) -> BTreeSet<PathBuf> {
        let items = self.backlog.locked().load();
        let open = items
            .into_iter()
            .filter(|i| matches!(i.status, ItemStatus::Open | ItemStatus::Proposed))
            .filter_map(|i| i.project);
        let live = self
            .listed()
            .into_iter()
            .filter(|s| !s.exited() && s.agent_behind().is_some())
            .map(|s| s.info().cwd);
        open.chain(live)
            .filter(|d| d.is_dir() && project::in_git(d))
            .map(|d| project::root(&d))
            .collect()
    }

    /// The pull requests open items name.
    fn item_prs(&self) -> BTreeSet<String> {
        let items = self.backlog.locked().load();
        items
            .into_iter()
            .filter(|i| matches!(i.status, ItemStatus::Open | ItemStatus::Proposed))
            .filter(|i| !i.pr_merged)
            .filter_map(|i| i.pr)
            .collect()
    }

    /// `Signs`, now. Local git only.
    pub(crate) async fn pr_signs(self: &Arc<Self>) -> Signs {
        let me = self.clone();
        tokio::task::spawn_blocking(move || Signs {
            refs: me.pr_repos().iter().flat_map(|r| remote_refs(r)).collect(),
            prs: me.item_prs(),
        })
        .await
        .unwrap_or_default()
    }

    /// Searches each host for the user's open pull requests. What `gh pr view` says
    /// beside it is good for `ttl`.
    pub(crate) async fn search_mine(self: &Arc<Self>, ttl: Duration) {
        let me = self.clone();
        let read = move || {
            let repos: Vec<(PathBuf, Vec<(String, String)>)> = me
                .pr_repos()
                .into_iter()
                .map(|r| (r.clone(), remotes(&r)))
                .collect();
            let on: HashMap<PathBuf, String> = repos
                .iter()
                .map(|(r, at)| {
                    let host = at.iter().map(|(h, _)| h.as_str()).find(|h| h.contains('.'));
                    (r.clone(), host.unwrap_or(GITHUB).to_owned())
                })
                .collect();
            let mut hosts: BTreeSet<String> = on.values().cloned().collect();
            hosts.extend(me.item_prs().iter().filter_map(|u| host_of(u)));
            let answers = hosts
                .into_iter()
                .map(|host: String| {
                    let knows = |name: &str| {
                        repos
                            .iter()
                            .filter(|(_, at)| {
                                at.iter().any(|(h, n)| n == name && *real(h) == *host)
                            })
                            .map(|(r, _)| r.clone())
                            .collect()
                    };
                    let answer = search(&host, &knows);
                    (host, answer)
                })
                .collect();
            me.watching.locked().mine.searched(on, answers, ttl);
        };
        if let Err(e) = tokio::task::spawn_blocking(read).await {
            tracing::warn!("searching for pull requests failed: {e}");
        }
    }

    /// Looks a pull request up in the last search, and with `gh pr view` when it
    /// isn't there.
    pub(crate) fn pr_lookup(self: &Arc<Self>, ttl: Duration) -> PrLookup {
        let me = self.clone();
        Arc::new(move |dir, which| {
            let root = project::root(dir);
            let known = me.watching.locked().mine.known(&root, which, ttl);
            match known {
                Known::Read(pr) => pr,
                Known::Ask => {
                    let (pr, checks) = work::gh_view(dir, which, work::GH_TIMEOUT);
                    let mut watching = me.watching.locked();
                    watching.mine.viewed(&root, which, &pr, checks);
                    pr
                }
            }
        })
    }

    /// Lists the user's open pull requests no item or session's branch has, and reads
    /// what became of the ones listed that way before and not found now.
    pub(crate) async fn read_mine(&self, lookup: PrLookup) {
        let (found, gone) = {
            let w = self.watching.locked();
            let mut found = w.mine.listed();
            found.retain(|f| !w.read_now(&f.url));
            let gone: Vec<_> = w
                .all()
                .into_iter()
                .filter(|p| p.item.is_none() && !w.read_now(&p.url))
                .filter(|p| found.iter().all(|f| f.url != p.url))
                .collect();
            (found, gone)
        };
        let mut read: Vec<(String, PathBuf, Option<String>, Pr)> = found
            .into_iter()
            .filter_map(|mut f| Some((f.url, f.projects.pop()?, Some(f.branch), f.pr)))
            .collect();
        for p in gone {
            let (ask, dir, url) = (Arc::clone(&lookup), p.project.clone(), p.url.clone());
            let pr = tokio::task::spawn_blocking(move || ask(&dir, &url))
                .await
                .unwrap_or(Pr::Unknown);
            read.push((p.url, p.project, p.branch, pr));
        }
        for (url, project, branch, pr) in read {
            let now = crate::session::now_ms() / 1000;
            let pr = self.foresee(&url, pr);
            self.settle_pr(&pr);
            let mut w = self.watching.locked();
            w.saw(&url, project, None, branch, &pr, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_names_its_host_and_repository() {
        let read = |url| remote(url).map(|(h, n)| format!("{h} {n}"));
        for url in [
            "https://github.com/Me/App",
            "https://token@github.com/me/app.git",
            "git@github.com:me/app.git",
            "ssh://git@github.com:22/me/app.git",
        ] {
            assert_eq!(read(url).as_deref(), Some("github.com me/app"), "{url}");
        }
        assert_eq!(
            read("gh-work:acme/web").as_deref(),
            Some("gh-work acme/web")
        );
        assert_eq!(real("gh-work"), "github.com");
        for path in [
            "../origin.git",
            "/srv/a/b.git",
            "C:/repos/app",
            "file:///a/b",
        ] {
            assert_eq!(read(path), None, "{path}");
        }
    }

    #[test]
    fn every_review_state_is_told_apart() {
        let says = |v: Value| approval(&v).label();
        let asked = json!({"nodes": [{"requestedReviewer": {"login": "ann"}},
            {"requestedReviewer": {"combinedSlug": "acme/web"}}, {"requestedReviewer": null}]});
        let gave = |state: &str| json!({"nodes": [{"state": state}]});
        for (node, want) in [
            (
                json!({"isDraft": true, "reviewDecision": "APPROVED"}),
                "draft",
            ),
            (
                json!({"reviewDecision": "REVIEW_REQUIRED", "reviewRequests": asked}),
                "waiting for review from ann, acme/web, a team",
            ),
            (
                json!({"reviewDecision": "REVIEW_REQUIRED"}),
                "waiting for review, nobody asked yet",
            ),
            (
                json!({"reviewDecision": "CHANGES_REQUESTED", "reviewRequests": asked}),
                "changes requested",
            ),
            (json!({"reviewDecision": "APPROVED"}), "approved"),
            // No verdict: the repository requires no review.
            (json!({"reviewDecision": null}), "no review needed"),
            (
                json!({"reviewRequests": asked, "latestOpinionatedReviews": gave("APPROVED")}),
                "waiting for review from ann, acme/web, a team",
            ),
            (
                json!({"latestOpinionatedReviews": gave("CHANGES_REQUESTED")}),
                "changes requested",
            ),
            (
                json!({"latestOpinionatedReviews": gave("APPROVED")}),
                "approved",
            ),
            (
                json!({"latestOpinionatedReviews": gave("DISMISSED")}),
                "no review needed",
            ),
        ] {
            assert_eq!(says(node.clone()), want, "{node}");
        }
    }

    #[test]
    fn a_search_reads_as_gh_pr_view_does() {
        let node = json!({"url": "https://github.com/o/r/pull/7", "state": "OPEN",
        "mergeable": "MERGEABLE", "headRefOid": "h1", "author": {"login": "me"},
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": [
            {"name": "lint", "status": "COMPLETED", "conclusion": "FAILURE",
             "startedAt": "2027-01-01T00:00:10Z", "completedAt": "2027-01-01T00:01:00Z",
             "detailsUrl": "https://github.com/o/r/actions/runs/5/job/1",
             "checkSuite": {"workflowRun": {"workflow": {"name": "CI"}}}},
            {"context": "bamboo", "state": "PENDING", "createdAt": "2027-01-01T00:00:00Z"}
        ]}}}}]}});
        let (pr, checks) = work::read_pr(&as_viewed(&node), 1_900_000_000);
        let Pr::Open {
            failed, settled, ..
        } = pr
        else {
            panic!("{pr:?}");
        };
        assert_eq!(
            (failed[0].name.as_str(), failed[0].run),
            ("CI / lint", Some(5))
        );
        assert!(!settled);
        let said = checks.unwrap().said;
        // The status counts, and started first: 2027-01-01T00:00:00Z.
        assert_eq!(
            (said.done, said.total, said.started_at),
            (1, 2, Some(1_798_761_600))
        );
    }

    const URL: &str = "https://github.com/o/r/pull/7";

    fn open(url: &str) -> Pr {
        Pr::Open {
            url: url.into(),
            failed: vec![],
            conflicts: None,
            head: "h1".into(),
            settled: true,
            author: "me".into(),
        }
    }

    fn answers(found: &[(&str, &str)]) -> BTreeMap<String, Option<Answer>> {
        let found = found
            .iter()
            .map(|(url, branch)| Found {
                url: (*url).into(),
                branch: (*branch).into(),
                pr: open(url),
                checks: None,
                approval: approval(&json!({})),
                projects: vec!["/r".into()],
            })
            .collect();
        let login = "me".into();
        BTreeMap::from([(GITHUB.to_owned(), Some(Answer { login, found }))])
    }

    /// The search answers; what it doesn't have is asked about, once in a while, and
    /// at once when it was open before. A failed search leaves everything unread.
    #[test]
    fn a_lookup_asks_only_what_the_search_cant_say() {
        let ttl = Duration::from_secs(300);
        let root = Path::new("/r");
        let on = || HashMap::from([(PathBuf::from("/r"), GITHUB.to_owned())]);
        let mut m = Mine::default();
        m.searched(on(), answers(&[(URL, "fix")]), ttl);
        for which in [URL, "fix"] {
            assert!(matches!(
                m.known(root, which, ttl),
                Known::Read(Pr::Open { .. })
            ));
        }
        assert!(matches!(m.known(root, "other", ttl), Known::Ask));
        m.viewed(root, "other", &Pr::None, None);
        assert!(matches!(m.known(root, "other", ttl), Known::Read(Pr::None)));
        assert!(matches!(m.known(root, "other", Duration::ZERO), Known::Ask));

        m.searched(on(), BTreeMap::from([(GITHUB.to_owned(), None)]), ttl);
        for which in [URL, "fix"] {
            assert!(matches!(
                m.known(root, which, ttl),
                Known::Read(Pr::Unknown)
            ));
        }
        // Back, without it: merged or closed since.
        m.searched(on(), answers(&[]), ttl);
        m.viewed(root, URL, &Pr::Unknown, None);
        for which in [URL, "fix"] {
            assert!(matches!(m.known(root, which, ttl), Known::Ask));
        }
        m.viewed(root, URL, &Pr::merged(URL), None);
        assert!(matches!(
            m.known(root, URL, ttl),
            Known::Read(Pr::Merged { .. })
        ));
        m.forget_views();
        assert!(matches!(m.known(root, URL, ttl), Known::Ask));

        assert!(m.theirs(URL, "ann") && !m.theirs(URL, "Me") && !m.theirs(URL, ""));
        assert!(
            !m.theirs("https://ghe.corp/o/r/pull/1", "ann"),
            "not searched"
        );
    }

    /// A pass that searched and found `URL` with these checks, and read it at `now`.
    fn pass(w: &mut crate::watching::Watching, pr: Pr, checks: Checks, now: u64) -> Pr {
        let mut found = answers(&[(URL, "fix")]);
        found.get_mut(GITHUB).unwrap().as_mut().unwrap().found[0].checks = Some(checks);
        w.begin();
        w.mine.searched(HashMap::new(), found, Duration::ZERO);
        let pr = w.foresee(URL, pr, now);
        w.saw(URL, "/r".into(), None, Some("fix".into()), &pr, now);
        pr
    }

    fn so_far(done: u32, total: u32) -> Checks {
        let said = valkyrie_proto::PrChecks {
            done,
            total,
            started_at: Some(90),
        };
        let running = done < total;
        Checks { said, running }
    }

    fn settled(pr: &Pr) -> bool {
        matches!(pr, Pr::Open { settled: true, .. })
    }

    /// Backlog #816: a green PR GitHub won't merge yet, a draft or one whose required
    /// review isn't given, is no move of the user's: not from its agent's own pull
    /// request or wrap-up, nor as one left in review. A review only asked for is no
    /// reason to wait.
    #[tokio::test]
    async fn a_merge_github_refuses_isnt_in_needs_you() {
        let dir = std::env::temp_dir().join(format!("valkyrie-816-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (r, _) = crate::new_registry(
            dir.join("v.sock"),
            &dir.join("state"),
            Path::new("/bin/true"),
            1,
            0,
            7,
            false,
        )
        .unwrap();
        let spec = valkyrie_proto::SpawnSpec {
            command: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: Some(dir.clone()),
            size: valkyrie_proto::Size { cols: 40, rows: 10 },
            ..Default::default()
        };
        let s = crate::session::Session::spawn(5, spec, &r.host).unwrap();
        r.sessions.locked().insert(5, s.clone());
        s.hook(
            "claude",
            1,
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"}),
        );
        s.hook("claude", 1, json!({"hook_event_name": "Stop"}));
        let root = valkyrie_context::project::root(&dir);
        let asked = json!({"nodes": [{"requestedReviewer": {"login": "ann"}}]});
        let none = Vec::<String>::new();
        let merge = vec!["merge PR #7".to_owned()];
        for (node, want) in [
            (json!({}), &merge),
            (json!({"isDraft": true}), &none),
            (json!({"reviewDecision": "REVIEW_REQUIRED"}), &none),
            (json!({"reviewDecision": "CHANGES_REQUESTED"}), &none),
            (json!({"reviewRequests": asked}), &merge),
            (json!({"reviewDecision": "APPROVED"}), &merge),
        ] {
            let mut found = answers(&[(URL, "fix")]);
            found.get_mut(GITHUB).unwrap().as_mut().unwrap().found[0].approval = approval(&node);
            {
                let mut w = r.watching.locked();
                w.begin();
                w.mine.searched(HashMap::new(), found, Duration::ZERO);
                w.saw(URL, root.clone(), None, Some("fix".into()), &open(URL), 100);
            }
            let moves = || {
                r.reclassify(&s);
                let moves = r.compute_moves().into_iter().map(|m| m.text);
                moves.collect::<Vec<_>>()
            };
            s.saw_pr(crate::lifecycle::seen(&open(URL)).unwrap());
            s.set_wrap(None);
            assert_eq!(moves(), *want, "its own, {node}");
            s.set_wrap(Some(valkyrie_proto::Wrap {
                you: merge.clone(),
                ..Default::default()
            }));
            assert_eq!(moves(), *want, "wrapped up, {node}");
            s.set_wrap(None);
            s.saw_waiting_pr(crate::lifecycle::seen(&open(URL)).unwrap());
            assert_eq!(moves(), *want, "left in review, {node}");
        }
        s.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn its_read_often_only_while_checks_run() {
        let mut w = crate::watching::Watching::default();
        pass(&mut w, open(URL), so_far(1, 2), 100);
        assert!(w.running(100));
        let shown = w.get(URL).unwrap();
        assert_eq!(shown.checks, Some(so_far(1, 2).said));
        assert_eq!(shown.approval.unwrap().state, Approval::NotNeeded);
        // Unread: still as it was.
        pass(&mut w, Pr::Unknown, so_far(1, 2), 125);
        assert!(w.running(125));
        pass(&mut w, open(URL), so_far(2, 2), 150);
        assert!(!w.running(150));
        // A new push lists no checks for a while: neither green nor left for later.
        let pushed = || match open(URL) {
            Pr::Open {
                url,
                failed,
                conflicts,
                settled,
                author,
                ..
            } => Pr::Open {
                url,
                failed,
                conflicts,
                head: "h2".into(),
                settled,
                author,
            },
            _ => unreachable!(),
        };
        assert!(!settled(&pass(&mut w, pushed(), so_far(0, 0), 200)));
        assert!(w.running(200));
        assert!(settled(&pass(&mut w, pushed(), so_far(0, 0), 261)));
        assert!(!w.running(261));
        assert_eq!(w.get(URL).unwrap().detail, "merges cleanly, no checks");
    }

    #[test]
    fn a_red_check_waits_for_the_others_five_minutes_at_most() {
        let red = || match open(URL) {
            Pr::Open {
                url,
                conflicts,
                head,
                author,
                ..
            } => Pr::Open {
                url,
                failed: vec![work::Check {
                    name: "lint".into(),
                    url: String::new(),
                    run: None,
                    cancelled: false,
                }],
                conflicts,
                head,
                settled: false,
                author,
            },
            _ => unreachable!(),
        };
        let mut w = crate::watching::Watching::default();
        pass(&mut w, red(), so_far(1, 3), 100);
        assert_eq!(w.get(URL).unwrap().state, valkyrie_proto::PrState::Red);
        assert!(w.early(URL, 100));
        pass(&mut w, red(), so_far(2, 3), 399);
        assert!(w.early(URL, 399));
        assert!(!w.early(URL, 400), "long enough");
        let mut w = crate::watching::Watching::default();
        pass(&mut w, red(), so_far(3, 3), 100);
        assert!(!w.early(URL, 100), "they're all done");
    }
}
