//! `valk decide`, `valk decisions` and the context hook (ADR-0007).

use anyhow::{Context, Result};
use clap::Subcommand;
use std::io::Read;
use std::path::{Path, PathBuf};
use valkyrie_proto::client::Client;
use valkyrie_proto::{Decision, DecisionKind, DecisionStatus, NewDecision, NoWindow, ReviewAction};

#[derive(Subcommand)]
pub enum DecisionsCmd {
    /// Make a proposed decision active: agents get it from their next session start.
    Accept { id: u32 },
    /// Turn a proposal down.
    Reject { id: u32 },
    /// Retire an active decision that no longer holds.
    Retire { id: u32 },
    /// Bring a retired decision back: agents get it again from their next session start.
    Restore { id: u32 },
    /// Say an active decision still holds (one flagged as maybe out of date).
    Confirm { id: u32 },
    /// Put an active decision's body in every session's block, not only its
    /// title. Constraints always have theirs; `preview` shows what it costs.
    Pin { id: u32 },
    /// Back to a title in the block, its body read when an agent needs it.
    Unpin { id: u32 },
    /// How this project's decisions are doing: what waits on you, what may be
    /// out of date.
    Health,
    /// Each decision in use with its evidence, what needs a look first; keep,
    /// reword or retire them here or in Memory → Check-up (TUI, web).
    Review,
    /// Show one decision in full, with where it came from.
    Show { id: u32 },
    /// Find decisions by their words, best first (with --all, ended ones too).
    Search {
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// Print the block agents get at session start.
    Preview,
    /// Where a decision applies: path globs relative to the project root
    /// (`crates/valkyrie-tui/**`). Agents get its body the first time they read
    /// or edit a file in them. With only an id, shows its scope.
    Scope {
        /// The decision.
        #[arg(required_unless_present = "propose")]
        id: Option<u32>,
        /// The globs to set; they replace its scope.
        #[arg(value_name = "GLOB")]
        globs: Vec<String>,
        /// Let it apply everywhere: clear its scope.
        #[arg(long, conflicts_with_all = ["globs", "accept", "decline"])]
        everywhere: bool,
        /// Accept the scope proposed for it.
        #[arg(long, conflicts_with_all = ["globs", "decline"])]
        accept: bool,
        /// Turn down the scope proposed for it; it isn't proposed again.
        #[arg(long, conflicts_with = "globs")]
        decline: bool,
        /// Have a small model propose a scope, once, for each active decision
        /// that has none. You review each before it applies.
        #[arg(long, conflicts_with_all = ["id", "globs", "everywhere", "accept", "decline"])]
        propose: bool,
    },
    /// Copy the active decisions into <repo>/.valkyrie/decisions/ for git.
    Export,
    /// Find what you keep telling agents in this repo's transcripts, and have a
    /// small model propose the decisions that would make repeating it unnecessary.
    /// Codex transcripts are read only when `auto` is `all`.
    Mine {
        /// How many days of transcripts to read.
        #[arg(long, default_value_t = 30)]
        days: u64,
        /// Show what you repeat; send nothing to the model and propose nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Have a small model turn what a session did into a skill: a procedure for the
    /// next agent, or a fix to a skill the session followed. Proposed for review.
    /// Claude sessions only.
    Learn {
        /// The session (default: this one).
        session: Option<valkyrie_proto::SessionId>,
        /// What the procedure is, if the session did more than one thing.
        #[arg(long)]
        about: Option<String>,
    },
    /// Which sessions' corrections to agents a small model reads, to propose the
    /// rules in them: off, claude (the default) or all (Codex sessions too, whose
    /// conversations then also go to Anthropic). Without one, shows which.
    Auto {
        #[arg(value_parser = parse_auto)]
        mode: Option<valkyrie_proto::AutoMode>,
    },
}

fn parse_auto(s: &str) -> Result<valkyrie_proto::AutoMode, String> {
    valkyrie_proto::AutoMode::parse(s).ok_or_else(|| "off, claude or all".into())
}

pub fn parse_kind(s: &str) -> Result<DecisionKind, String> {
    DecisionKind::parse(s).ok_or_else(|| {
        let all: Vec<_> = DecisionKind::ALL.iter().map(|k| k.as_str()).collect();
        format!("one of {}", all.join(", "))
    })
}

pub struct Decide {
    pub title: String,
    pub body: Option<String>,
    pub kind: DecisionKind,
    pub propose: bool,
    pub supersedes: Option<u32>,
    pub review_in: Option<u32>,
    /// Into the user's habits (ADR-0016 §1), not the project's.
    pub user: bool,
    /// Path globs it applies to; empty: the files it names.
    pub scope: Vec<String>,
}

pub async fn decide(client: &Client, args: Decide) -> Result<()> {
    let cwd = match args.user {
        true => valkyrie_context::project::user(),
        false => std::env::current_dir()?,
    };
    let body = match args.body.as_deref() {
        Some("-") => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            text
        }
        Some(body) => body.to_owned(),
        None => String::new(),
    };
    let d = client
        .decide(NewDecision {
            cwd,
            title: args.title,
            body,
            kind: args.kind,
            propose: args.propose,
            supersedes: args.supersedes,
            review_every: args.review_in,
            session: std::env::var("VALK_SESSION")
                .ok()
                .and_then(|s| s.parse().ok()),
            scope: (!args.scope.is_empty()).then_some(args.scope),
        })
        .await?;
    match d.status {
        DecisionStatus::Active => println!("#{} recorded: {}", d.id, d.title),
        _ => println!(
            "#{} proposed: {} (the user reviews it in Valkyrie before it applies)",
            d.id, d.title
        ),
    }
    Ok(())
}

pub async fn decisions(
    client: &Client,
    all: bool,
    user: bool,
    cmd: Option<DecisionsCmd>,
) -> Result<()> {
    let here = std::env::current_dir()?;
    let cwd = match user {
        true => valkyrie_context::project::user(),
        false => here.clone(),
    };
    let root = valkyrie_context::project::root(&cwd);
    if user
        && matches!(
            cmd,
            Some(
                DecisionsCmd::Preview
                    | DecisionsCmd::Scope { .. }
                    | DecisionsCmd::Pin { .. }
                    | DecisionsCmd::Unpin { .. }
                    | DecisionsCmd::Export
                    | DecisionsCmd::Mine { .. }
                    | DecisionsCmd::Learn { .. }
                    | DecisionsCmd::Auto { .. }
            )
        )
    {
        anyhow::bail!("that's for a project's decisions; drop --user");
    }
    let review = async |id, action| -> Result<()> {
        let d = client.review(root.clone(), id, action, None).await?;
        println!("#{} {}: {}", d.id, d.status.as_str(), d.title);
        Ok(())
    };
    match cmd {
        Some(DecisionsCmd::Accept { id }) => review(id, ReviewAction::Accept).await,
        Some(DecisionsCmd::Reject { id }) => review(id, ReviewAction::Reject).await,
        Some(DecisionsCmd::Retire { id }) => review(id, ReviewAction::Retire).await,
        Some(DecisionsCmd::Restore { id }) => review(id, ReviewAction::Restore).await,
        Some(DecisionsCmd::Confirm { id }) => review(id, ReviewAction::Confirm).await,
        Some(DecisionsCmd::Pin { id }) => review(id, ReviewAction::Pin).await,
        Some(DecisionsCmd::Unpin { id }) => review(id, ReviewAction::Unpin).await,
        Some(DecisionsCmd::Health) => {
            let list = client.decisions(Some(cwd)).await?;
            // Your habits act in every project, so a project's health has them too.
            let habits = match user {
                true => Vec::new(),
                false => {
                    client
                        .decisions(Some(valkyrie_context::project::user()))
                        .await?
                }
            };
            print_health(&root, &list, &habits);
            Ok(())
        }
        Some(DecisionsCmd::Review) => {
            let cards = client.decision_cards(Some(cwd)).await?;
            print_review(&root, &cards);
            Ok(())
        }
        Some(DecisionsCmd::Show { id }) => {
            let list = client.decisions(Some(cwd)).await?;
            let d = list
                .iter()
                .find(|d| d.id == id)
                .with_context(|| format!("no decision #{id} in {}", where_(&root)))?;
            print!("{}", valkyrie_context::render(d));
            if let Some(session) = reader()
                && d.status == DecisionStatus::Active
            {
                let store = valkyrie_context::Store::new(store_base());
                record_served(
                    &store,
                    &root,
                    &session,
                    [(d.id, valkyrie_context::served::Layer::Show)],
                );
            }
            if let Some(Ok(step)) = valkyrie_context::policy::step(&d.body) {
                println!(
                    "\nA supervisor step (ADR-0019 §3): active, it runs {} on a {} pull request's \
                     idle session without asking, while the Context setting and `valk \
                     supervise` are on. Retire it to be asked again.",
                    step.action.as_str(),
                    step.on.as_str()
                );
            } else if d.kind == DecisionKind::Policy {
                print_policy(client, &here).await?;
            }
            if d.kind == DecisionKind::Policy {
                print_overrides(&root, d);
            }
            print_restated(&root, d);
            Ok(())
        }
        Some(DecisionsCmd::Search { words }) => {
            let list = client.decisions(Some(cwd)).await?;
            let found = valkyrie_context::find::search(&list, &words.join(" "), all);
            if found.is_empty() {
                println!(
                    "no decision has those words; `{} decisions` lists them all",
                    valk_command()
                );
                return Ok(());
            }
            for d in &found {
                println!("{}", valkyrie_context::find::line(d));
            }
            if let Some(session) = reader() {
                let store = valkyrie_context::Store::new(store_base());
                record_served(
                    &store,
                    &root,
                    &session,
                    found
                        .iter()
                        .filter(|d| d.status == DecisionStatus::Active)
                        .take(valkyrie_context::served::MAX_SEARCH_SERVED)
                        .map(|d| (d.id, valkyrie_context::served::Layer::Search)),
                );
            }
            Ok(())
        }
        Some(DecisionsCmd::Scope { propose: true, .. }) => {
            propose_scopes(client, &cwd, &root).await
        }
        Some(DecisionsCmd::Scope {
            id: Some(id),
            globs,
            everywhere,
            accept,
            decline,
            propose: false,
        }) => {
            let list = client.decisions(Some(cwd)).await?;
            let d = list
                .iter()
                .find(|d| d.id == id)
                .with_context(|| format!("no decision #{id} in {}", where_(&root)))?;
            let action = if accept {
                let Some(proposed) = d.proposed_scope.clone() else {
                    anyhow::bail!("#{id} has no proposed scope");
                };
                ReviewAction::Scope { scope: proposed }
            } else if decline {
                ReviewAction::DeclineScope
            } else if everywhere || !globs.is_empty() {
                ReviewAction::Scope { scope: globs }
            } else {
                println!("#{id} {}", d.title);
                println!("  scope: {}", scope_text(&d.scope));
                if let Some(p) = &d.proposed_scope {
                    println!(
                        "  proposed: {} (`valk decisions scope {id} --accept` or --decline)",
                        p.join(", ")
                    );
                }
                return Ok(());
            };
            let d = client.review(root.clone(), id, action, None).await?;
            println!("#{} scope: {}", d.id, scope_text(&d.scope));
            Ok(())
        }
        Some(DecisionsCmd::Scope { .. }) => unreachable!("clap requires an id without --propose"),
        Some(DecisionsCmd::Preview) => {
            let list = client.decisions(Some(cwd)).await?;
            let valk = valk_command();
            let user = client
                .decisions(Some(valkyrie_context::project::user()))
                .await?;
            let budget = valkyrie_context::inject::BUDGET;
            // What a Claude session Valkyrie starts gets: the skill is loaded there.
            let (block, shown) =
                valkyrie_context::inject::laid_out(&root, &list, budget, &valk, true);
            print!(
                "{}{block}{}{}",
                valkyrie_context::inject::habits(&user, &valk),
                valkyrie_context::inject::upstream(&root, &valk),
                wiki_index(&valkyrie_context::Store::new(store_base()), &root, &valk)
            );
            // On stderr, so the block itself can still be piped.
            eprintln!(
                "({} of {budget} characters: {} in full, {} as titles. \
                 `valk decisions pin <id>` puts one in full.)",
                block.len(),
                shown.whole.len(),
                shown.titles.len()
            );
            Ok(())
        }
        Some(DecisionsCmd::Auto { mode }) => {
            let mode = client.auto(mode).await?;
            println!(
                "{mode}: {}",
                match mode.as_str() {
                    "off" => "corrections aren't read",
                    "all" =>
                        "corrections in Claude and Codex sessions are read by a small model \
                              (claude -p --model haiku, no tools), which proposes the rules in them",
                    _ =>
                        "corrections in Claude sessions are read by a small model (claude -p \
                          --model haiku, no tools), which proposes the rules in them",
                }
            );
            Ok(())
        }
        Some(DecisionsCmd::Mine { days, dry_run }) => {
            mine(client, &cwd, &root, days, dry_run).await
        }
        Some(DecisionsCmd::Learn { session, about }) => {
            let session = match session {
                Some(id) => id,
                None => std::env::var("VALK_SESSION")
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .context("which session? `valk decisions learn <session>`")?,
            };
            learn(client, session, about).await
        }
        Some(DecisionsCmd::Export) => {
            // The daemon's store, as the daemon would read it.
            let store = valkyrie_context::Store::new(store_base());
            let checkout = valkyrie_context::project::checkout(&cwd);
            for path in store.export(&root, &checkout)? {
                println!("{}", path.display());
            }
            Ok(())
        }
        None => {
            let list = client.decisions(Some(cwd)).await?;
            print_list(&root, &list, all);
            Ok(())
        }
    }
}

/// A decision's scope as the user reads it.
fn scope_text(scope: &[String]) -> String {
    match scope.is_empty() {
        true => "everywhere".into(),
        false => scope.join(", "),
    }
}

/// `valk decisions scope --propose`: a small model proposes, once, a scope for
/// each active decision in `root` that has none (ADR-0014 §2). The user reviews
/// each; one the model says holds everywhere is marked asked, with no card.
async fn propose_scopes(client: &Client, cwd: &Path, root: &Path) -> Result<()> {
    use valkyrie_context::{model, scope};
    let auto = valkyrie_proto::AutoMode::parse(&client.auto(None).await?);
    // `auto off` keeps what's in your project on this machine; that holds here too.
    anyhow::ensure!(
        auto.is_some_and(|a| a != valkyrie_proto::AutoMode::Off),
        "`valk decisions auto` is off, so nothing goes to the model; set scopes yourself with \
         `valk decisions scope N GLOB…`"
    );
    let known = client.decisions(Some(cwd.to_owned())).await?;
    let ask: Vec<Decision> = known
        .into_iter()
        .filter(|d| d.status == DecisionStatus::Active)
        .filter(|d| !matches!(d.kind, DecisionKind::Skill | DecisionKind::Policy))
        .filter(|d| !d.scope_asked && d.scope.is_empty() && d.proposed_scope.is_none())
        .collect();
    if ask.is_empty() {
        println!("Every active decision here has had its scope settled; nothing to ask.");
        return Ok(());
    }
    let checkout = valkyrie_context::project::checkout(cwd);
    let paths = scope::paths(&checkout);
    anyhow::ensure!(
        !paths.is_empty(),
        "{} isn't a git checkout with files in it: there are no paths to scope to",
        checkout.display()
    );
    eprintln!(
        "Asking a small model (claude -p --model haiku, no tools) to scope {} decisions…",
        ask.len()
    );
    let prompt = scope::prompt(&ask, &paths);
    let dir = store_base();
    let reply = tokio::task::spawn_blocking(move || {
        valkyrie_proto::ensure_private_dir(&dir)?;
        model::ask(
            &model::command(scope::SYSTEM),
            &prompt,
            &dir,
            std::time::Duration::from_secs(180),
        )
    })
    .await??;
    let replied = scope::parse_reply(&reply);
    let (mut proposed, mut everywhere) = (0, 0);
    for d in &ask {
        // Left out of the reply: asked again next time.
        let Some(globs) = replied.get(&d.id) else {
            continue;
        };
        let globs = scope::proposed(globs, &checkout);
        let action = ReviewAction::ProposeScope {
            scope: globs.clone(),
        };
        match client.review(root.to_owned(), d.id, action, None).await {
            Ok(_) if globs.is_empty() => everywhere += 1,
            Ok(_) => {
                println!("#{} {}: {}", d.id, d.title, globs.join(", "));
                proposed += 1;
            }
            Err(e) => eprintln!("#{}: {e:#}", d.id),
        }
    }
    println!(
        "{proposed} {} proposed, {everywhere} {} everywhere{}.",
        if proposed == 1 { "scope" } else { "scopes" },
        if everywhere == 1 { "holds" } else { "hold" },
        match proposed {
            0 => String::new(),
            _ => "; review them with `valk decisions scope N --accept|--decline`, the TUI or \
                  your phone"
                .into(),
        }
    );
    Ok(())
}

/// How a scope is named to the user: a project's root, or their habits.
fn where_(root: &Path) -> String {
    match valkyrie_context::project::is_user(root) {
        true => "your habits".into(),
        false => root.display().to_string(),
    }
}

/// The `ship` policy in effect in `here`'s project, the user's habit with the
/// project's settings over it (ADR-0016 §1), and where each setting came from.
async fn print_policy(client: &Client, here: &Path) -> Result<()> {
    use valkyrie_context::project;
    let root = project::root(here);
    let ship = valkyrie_context::policy::ship(
        &client.decisions(Some(here.to_path_buf())).await?,
        &client.decisions(Some(project::user())).await?,
    );
    println!("\nIn effect in {}:", root.display());
    match ship {
        Some(ship) => {
            for line in ship.describe().lines() {
                println!("  {line}");
            }
        }
        None => println!(
            "  no ship policy: neither your habits nor this project's settings say how far to \
             ship (`until`)"
        ),
    }
    Ok(())
}

/// `valk decisions mine`: what you said again and again in this repository's
/// transcripts, and the decisions a small model proposes from it.
async fn mine(client: &Client, cwd: &Path, root: &Path, days: u64, dry_run: bool) -> Result<()> {
    use valkyrie_context::{extract, mine, model};
    let auto = valkyrie_proto::AutoMode::parse(&client.auto(None).await?);
    let codex = auto == Some(valkyrie_proto::AutoMode::All);
    let home = valkyrie_proto::home_dir();
    let claude_home = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let since = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(days.saturating_mul(86_400)))
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    let root_owned = root.to_owned();
    let (read, repeats) = tokio::task::spawn_blocking(move || {
        let codex_home = codex.then_some(codex_home.as_path());
        let sessions: Vec<Vec<String>> =
            mine::transcripts(&root_owned, &claude_home, codex_home, since)
                .iter()
                .filter_map(|path| std::fs::read_to_string(path).ok())
                .map(|jsonl| mine::said(&jsonl))
                .collect();
        (sessions.len(), mine::repeats(&sessions))
    })
    .await?;
    if repeats.is_empty() {
        println!(
            "Nothing said {}+ times in {}+ sessions ({read} transcripts from the last {days} days).",
            mine::MIN_TIMES,
            mine::MIN_SESSIONS,
        );
        return Ok(());
    }
    if dry_run {
        for r in &repeats {
            println!("{}x in {} sessions:", r.said.len(), r.sessions);
            for s in r.said.iter().take(3) {
                println!("  - {s}");
            }
        }
        return Ok(());
    }
    // `auto off` keeps your conversations on this machine; that holds here too.
    anyhow::ensure!(
        auto.is_some_and(|a| a != valkyrie_proto::AutoMode::Off),
        "`valk decisions auto` is off, so nothing goes to the model; --dry-run shows what you repeat"
    );
    eprintln!(
        "Asking a small model (claude -p --model haiku, no tools) about {} repeats from {read} sessions…",
        repeats.len(),
    );
    let mut known = client.decisions(Some(cwd.to_owned())).await?;
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prompt = mine::prompt(&name, &known, &repeats)
        + &valkyrie_context::scope::paths(&valkyrie_context::project::checkout(cwd));
    let dir = store_base();
    let reply = tokio::task::spawn_blocking(move || {
        valkyrie_proto::ensure_private_dir(&dir)?;
        model::ask(
            &model::command(mine::SYSTEM),
            &prompt,
            &dir,
            std::time::Duration::from_secs(120),
        )
    })
    .await??;
    let mut proposed = 0;
    for (found, group) in mine::parse_reply(&reply, &repeats) {
        if extract::already_known(&found.title, &known) {
            continue;
        }
        let r = &repeats[group];
        let quote = mine::quote(&r.said[0]);
        let d = client
            .decide(NewDecision {
                cwd: cwd.to_owned(),
                title: found.title,
                body: format!(
                    "{}\n\nYou said this {} times in {} sessions, like “{quote}”",
                    found.body,
                    r.said.len(),
                    r.sessions
                ),
                kind: found.kind,
                propose: true,
                supersedes: None,
                review_every: None,
                session: std::env::var("VALK_SESSION")
                    .ok()
                    .and_then(|s| s.parse().ok()),
                scope: Some(valkyrie_context::scope::proposed(
                    &found.scope,
                    &valkyrie_context::project::checkout(cwd),
                ))
                .filter(|s| !s.is_empty()),
            })
            .await?;
        println!("#{} proposed: {}", d.id, d.title);
        known.push(d);
        proposed += 1;
    }
    if proposed == 0 {
        println!(
            "Nothing a decision would fix in what you repeat ({} repeats looked at).",
            repeats.len()
        );
    } else {
        println!("Review them with `valk decisions`, the TUI home screen or the web app.");
    }
    Ok(())
}

/// `valk decisions learn`: the skill in what one session did.
async fn learn(
    client: &Client,
    id: valkyrie_proto::SessionId,
    about: Option<String>,
) -> Result<()> {
    use valkyrie_context::{extract, model, skill};
    let auto = valkyrie_proto::AutoMode::parse(&client.auto(None).await?);
    // `auto off` keeps your conversations on this machine; that holds here too.
    anyhow::ensure!(
        auto.is_some_and(|a| a != valkyrie_proto::AutoMode::Off),
        "`valk decisions auto` is off, so nothing goes to the model"
    );
    let info = client
        .list()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .with_context(|| format!("no session {id}"))?;
    anyhow::ensure!(
        info.status.agent == "claude",
        "session {id} isn't a Claude session; learn reads Claude transcripts only"
    );
    let chat = info
        .chat
        .clone()
        .with_context(|| format!("session {id} has no transcript Valkyrie knows of"))?;
    let jsonl =
        std::fs::read_to_string(&chat).with_context(|| format!("read {}", chat.display()))?;
    let digest = skill::digest(&jsonl);
    anyhow::ensure!(!digest.is_empty(), "session {id} has done nothing yet");
    let known = client.decisions(Some(info.cwd.clone())).await?;
    let root = valkyrie_context::project::root(&info.cwd);
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Only a skill shown whole may be rewritten: it would lose what wasn't.
    let (prompt, shown) = skill::prompt(&name, &known, &digest, about.as_deref());
    eprintln!(
        "Asking a small model (claude -p --model haiku, no tools) about {}…",
        info.name
    );
    let dir = store_base();
    let reply = tokio::task::spawn_blocking(move || {
        valkyrie_proto::ensure_private_dir(&dir)?;
        model::ask(
            &model::command(skill::SYSTEM),
            &prompt,
            &dir,
            std::time::Duration::from_secs(180),
        )
    })
    .await??;
    let Some((found, patch)) = skill::parse_reply(&reply, &shown) else {
        println!(
            "No procedure to keep in {} (or one a skill already covers).",
            info.name
        );
        return Ok(());
    };
    if patch.is_none() && extract::already_known(&found.title, &known) {
        println!("“{}” is already known.", found.title);
        return Ok(());
    }
    let d = client
        .decide(NewDecision {
            cwd: info.cwd.clone(),
            title: found.title,
            body: format!("{}\n\nLearned from the session {}.", found.body, info.name),
            kind: DecisionKind::Skill,
            propose: true,
            supersedes: patch,
            review_every: None,
            session: Some(id),
            scope: None,
        })
        .await?;
    match patch {
        Some(old) => println!("#{} proposed, to replace skill #{old}: {}", d.id, d.title),
        None => println!("#{} proposed: {}", d.id, d.title),
    }
    println!(
        "Review it with `valk decisions show {}`, the TUI or the web app.",
        d.id
    );
    Ok(())
}

/// What `valk decisions` says when `root` has nothing to list.
/// For your habits, the one `valk decide --user` takes: how far you ship.
fn empty_hint(root: &Path) -> String {
    if valkyrie_context::project::is_user(root) {
        // Body on stdin with `-`, which works the same in bash, zsh and fish.
        return "no decisions for your habits yet; record how far you ship:\n  \
                printf '%s\\n' 'template: ship' 'until: pr' | \
                valk decide --user -k policy \"<title>\" -"
            .into();
    }
    format!(
        "no decisions for {} yet: `valk decide \"<title>\" \"<why>\"`",
        where_(root)
    )
}

fn print_list(root: &Path, list: &[Decision], all: bool) {
    let shown: Vec<&Decision> = list
        .iter()
        .filter(|d| all || matches!(d.status, DecisionStatus::Active | DecisionStatus::Proposed))
        .collect();
    if shown.is_empty() {
        println!("{}", empty_hint(root));
        return;
    }
    for d in shown {
        let mut status = match (&d.fresh.review, d.status) {
            (Some(why), _) => format!(" (may be out of date: {why})"),
            (None, DecisionStatus::Active) => String::new(),
            (None, other) => format!(" ({})", other.as_str()),
        };
        if d.pinned && d.status == DecisionStatus::Active {
            status.push_str(" (pinned)");
        }
        if let Some(p) = d
            .proposed_scope
            .as_ref()
            .filter(|_| d.status == DecisionStatus::Active)
        {
            status.push_str(&format!(" (scope proposed: {})", p.join(", ")));
        } else if !d.scope.is_empty() {
            status.push_str(&format!(" [{}]", d.scope.join(", ")));
        }
        println!(
            "{:>4}  {:<10} {}{status}",
            format!("#{}", d.id),
            d.kind.as_str(),
            d.title
        );
    }
}

fn print_health(root: &Path, list: &[Decision], habits: &[Decision]) {
    let count = |s: DecisionStatus| list.iter().filter(|d| d.status == s).count();
    let flagged: Vec<&Decision> = list.iter().filter(|d| d.fresh.review.is_some()).collect();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let old = list
        .iter()
        .filter(|d| {
            d.status == DecisionStatus::Proposed && now.saturating_sub(d.created) > 7 * 86_400
        })
        .count();
    println!("{}", root.display());
    println!(
        "  {} active, {} proposed{}, {} rejected, {} retired or superseded",
        count(DecisionStatus::Active),
        count(DecisionStatus::Proposed),
        if old > 0 {
            format!(" ({old} over a week old)")
        } else {
            String::new()
        },
        count(DecisionStatus::Rejected),
        count(DecisionStatus::Retired) + count(DecisionStatus::Superseded),
    );
    for d in &flagged {
        println!(
            "  #{} may be out of date: {}",
            d.id,
            d.fresh.review.as_deref().unwrap_or("")
        );
    }
    // Past the date set when it was last confirmed (backlog #534).
    let past = valkyrie_context::stale::past_due(list, now);
    for d in &past {
        println!(
            "  {}",
            valkyrie_context::stale::past_review_line(d, &valk_command())
        );
    }
    let store = valkyrie_context::Store::new(store_base());
    let recurred = store.recurred(root, list);
    for (id, times) in &recurred {
        println!("  #{id} isn't working: {}", not_working(*times));
    }
    let overridden = overridden(&store, root, list, habits, now);
    for o in &overridden {
        println!("  {}", o.line);
        for line in &o.instead {
            println!("      {line}");
        }
    }
    // Whether the supervisor's watch on branches with no item reaches too far
    // (ADR-0019 §7): for the user to judge, so it isn't counted as waiting.
    if let Some(line) =
        valkyrie_context::steps::reach(&store.steps(root, now), &store.outcomes(root, now))
    {
        println!("  {line}");
    }
    // Corrections that told an agent again what an active decision says (#549).
    let restated = restated_lines(&store, root, list, habits, now);
    for (line, quotes) in &restated {
        println!("  {line}");
        for q in quotes {
            println!("      {q}");
        }
    }
    for line in unwatched_lines(root, list, habits) {
        println!("  {line}");
    }
    let unserved = store.unserved(root, list, now);
    for (id, days) in &unserved {
        println!("  #{id}: {}", valkyrie_context::served::says(*days));
    }
    let scopes: Vec<&Decision> = list
        .iter()
        .filter(|d| d.status == DecisionStatus::Active && d.proposed_scope.is_some())
        .collect();
    for d in &scopes {
        println!(
            "  #{} has a scope proposed: {} (`valk decisions scope {} --accept` or --decline)",
            d.id,
            d.proposed_scope.as_deref().unwrap_or_default().join(", "),
            d.id
        );
    }
    let waiting = count(DecisionStatus::Proposed)
        + scopes.len()
        + flagged.len()
        + past.len()
        + recurred.len()
        + overridden.len()
        + restated.len()
        + unserved.len();
    println!(
        "  {}",
        if waiting == 0 {
            "healthy: nothing waits on you".to_owned()
        } else {
            format!("{waiting} wait on you: valk decisions, the TUI or your phone")
        }
    );
    // Backlog #550: each decision with its evidence, to keep or retire.
    println!("  every decision with its evidence: valk decisions review, or Memory → Check-up");
}

/// `valk decisions review`: the queue, a decision a line with its evidence
/// under it, what needs a look first; those due only by date, and the quiet
/// ones, as lists of heads.
fn print_review(root: &Path, cards: &[valkyrie_proto::DecisionCard]) {
    use valkyrie_proto::CardGroup;
    println!("{}", root.display());
    if cards.is_empty() {
        println!("  nothing in use yet");
        return;
    }
    let tz = jiff::tz::TimeZone::system();
    let day = |at: u64| {
        i64::try_from(at)
            .ok()
            .and_then(|s| jiff::Timestamp::from_second(s).ok())
            .map_or_else(
                || "?".into(),
                |t| {
                    t.to_zoned_datetime(tz.clone())
                        .strftime("%Y-%m-%d")
                        .to_string()
                },
            )
    };
    let head = |c: &valkyrie_proto::DecisionCard| {
        let d = &c.decision;
        let habit = match d.project == valkyrie_context::project::user() {
            true => "your habit ",
            false => "",
        };
        format!(
            "{habit}#{} [{}, {}] {}",
            d.id,
            d.kind.as_str(),
            day(c.accepted),
            d.title
        )
    };
    for (group, label) in [
        (CardGroup::Look, "Needs a look"),
        (CardGroup::Due, "Due for a check"),
        (CardGroup::Working, "Working"),
        (CardGroup::Quiet, "No evidence either way"),
    ] {
        let these: Vec<_> = cards.iter().filter(|c| c.group == group).collect();
        if these.is_empty() {
            continue;
        }
        println!("\n  {label} ({})", these.len());
        for c in these {
            println!("  {}", head(c));
            if matches!(group, CardGroup::Due | CardGroup::Quiet) {
                continue;
            }
            if let Some(q) = &c.quote {
                println!("      from “{q}”");
            }
            println!(
                "      reached {} sessions in 90 days, read whole in {}",
                c.sessions, c.reads
            );
            for line in card_evidence(c) {
                println!("      {line}");
            }
        }
    }
    println!(
        "\n  keep: valk decisions confirm <id> · retire: valk decisions retire <id> · \
         pin: valk decisions pin <id> · reword: Memory → Check-up (TUI, web)"
    );
}

/// A card's evidence, a line each; what the TUI and web cards say too.
fn card_evidence(c: &valkyrie_proto::DecisionCard) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(o) = &c.overridden {
        out.push(format!(
            "overridden in {} of the {} sessions it kept going since",
            o.overridden, o.blocked
        ));
        out.extend(o.said.iter().map(|s| format!("  “{}”", s.said)));
    }
    if !c.restated.is_empty() {
        let n = c.restated.len();
        out.push(match c.restated_flagged {
            true => format!("you said it again in {n} sessions since: it isn't landing"),
            false => format!("you said something like it again in {n} session since"),
        });
        out.extend(c.restated.iter().map(|r| format!("  “{}”", r.said)));
    }
    if c.recurred > 0 {
        out.push(format!(
            "the failure it came from happened in {} sessions since",
            c.recurred
        ));
    }
    out.extend(c.churn.clone());
    out.extend(c.past_review.clone());
    if let Some(days) = c.unserved {
        out.push(format!("no session got it in {days} days of work"));
    }
    out
}

/// A policy the user keeps overriding: health's line for it, and what the user
/// did instead the last few times (backlog #308).
pub(crate) struct Overridden {
    pub line: String,
    pub instead: Vec<String>,
}

/// The policies in `root` and the user's habits that the user keeps
/// overriding (ADR-0013 §6).
pub(crate) fn overridden(
    store: &valkyrie_context::Store,
    root: &Path,
    list: &[Decision],
    habits: &[Decision],
    now: u64,
) -> Vec<Overridden> {
    use valkyrie_context::outcome::{self, says};
    let user = valkyrie_context::project::user();
    let tz = jiff::tz::TimeZone::system();
    let scoped = |scope: &Path, decisions: &[Decision], habit: bool| -> Vec<Overridden> {
        let records = store.outcomes(scope, now);
        outcome::flagged(&records, decisions)
            .iter()
            .map(|f| {
                let since = decisions
                    .iter()
                    .find(|d| d.id == f.id)
                    .map_or(0, valkyrie_context::stale::confirmed);
                let line = match habit {
                    false => format!("#{} is getting overridden: {}", f.id, says(f)),
                    true => format!(
                        "your habit #{} is getting overridden: {} (`valk decisions --user`)",
                        f.id,
                        says(f)
                    ),
                };
                let instead = outcome::instead(&records, f.id, since, outcome::HEALTH_QUOTED, &tz);
                Overridden { line, instead }
            })
            .collect()
    };
    let mut out = scoped(root, list, root == user);
    if root != user {
        out.extend(scoped(&user, habits, true));
    }
    out
}

/// Health's lines for the decisions in `root` and the user's habits (#551) that
/// keep being restated (#549): a line each, with the latest quotes under it.
pub(crate) fn restated_lines(
    store: &valkyrie_context::Store,
    root: &Path,
    list: &[Decision],
    habits: &[Decision],
    now: u64,
) -> Vec<(String, Vec<String>)> {
    use valkyrie_context::restated;
    let user = valkyrie_context::project::user();
    let tz = jiff::tz::TimeZone::system();
    let scoped = |scope: &Path, decisions: &[Decision]| -> Vec<(String, Vec<String>)> {
        let records = store.restated(scope, now);
        restated::flagged(&records, decisions)
            .into_iter()
            .map(|(id, times)| {
                let since = decisions
                    .iter()
                    .find(|d| d.id == id)
                    .map_or(0, valkyrie_context::stale::confirmed);
                let quotes = restated::quotes(&records, id, since, restated::HEALTH_QUOTED, &tz);
                let line = match scope == user {
                    true => restated::says_habit(id, times),
                    false => restated::says(id, times),
                };
                (line, quotes)
            })
            .collect()
    };
    let mut out = scoped(root, list);
    if root != user {
        out.extend(scoped(&user, habits));
    }
    out
}

/// Health's notes on the oldest active decisions in `root` and habits the
/// correction reader can't watch for restatements (#549): only
/// [`extract::MAX_KNOWN`] and [`extract::MAX_HABITS`] fit its prompt. For the
/// user to know, not to act on, so they aren't counted as waiting.
pub(crate) fn unwatched_lines(root: &Path, list: &[Decision], habits: &[Decision]) -> Vec<String> {
    use valkyrie_context::extract;
    let note = |decisions: &[Decision], what: &str, most: usize| {
        let cut = extract::unwatched(decisions);
        let ids: Vec<String> = cut.iter().map(|d| format!("#{}", d.id)).collect();
        (!cut.is_empty()).then(|| {
            format!(
                "{} of {what} aren't watched for restatements (only the {most} newest fit): {}",
                cut.len(),
                ids.join(", ")
            )
        })
    };
    let (ours, yours): (&[Decision], _) = match valkyrie_context::project::is_user(root) {
        true => (&[], list),
        false => (list, habits),
    };
    [
        note(ours, "the oldest active decisions", extract::MAX_KNOWN),
        note(yours, "your oldest habits", extract::MAX_HABITS),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `valk decisions show` on an active decision: the corrections that told an
/// agent again what it says, since it was accepted (#549).
fn print_restated(root: &Path, d: &Decision) {
    use valkyrie_context::restated;
    if !restated::recordable(d) {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let store = valkyrie_context::Store::new(store_base());
    let records = store.restated(root, now);
    let since = valkyrie_context::stale::confirmed(d);
    let times = restated::sessions(&records, d.id, since);
    if times == 0 {
        return;
    }
    println!(
        "
You told an agent this again in {times} session{} since you accepted it \
         (last {} days), newest first:",
        if times == 1 { "" } else { "s" },
        restated::DAYS
    );
    let tz = jiff::tz::TimeZone::system();
    for line in restated::quotes(
        &records,
        d.id,
        since,
        valkyrie_context::outcome::SHOW_QUOTED,
        &tz,
    ) {
        println!("  {line}");
    }
}

/// `valk decisions show` on a policy: how often it was overridden since it was
/// accepted, and what the user did instead (backlog #308).
fn print_overrides(root: &Path, d: &Decision) {
    use valkyrie_context::outcome;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let store = valkyrie_context::Store::new(store_base());
    let records = store.outcomes(root, now);
    let tally = outcome::tally(&records, d);
    if tally.blocked == 0 {
        return;
    }
    println!(
        "\nOverridden in {} of the {} sessions it kept going since it was accepted \
         (last {} days).",
        tally.overridden,
        tally.blocked,
        outcome::OUTCOME_DAYS
    );
    let tz = jiff::tz::TimeZone::system();
    let since = valkyrie_context::stale::confirmed(d);
    let lines = outcome::instead(&records, d.id, since, outcome::SHOW_QUOTED, &tz);
    if lines.is_empty() {
        return;
    }
    println!("What you did instead, newest first:");
    for line in &lines {
        println!("  {line}");
    }
}

/// Why a decision whose failure recurred `times` since it was accepted needs you.
pub(crate) fn not_working(times: usize) -> String {
    format!(
        "the failure it came from happened in {times} sessions since it was accepted; reword it \
         (`valk decisions` → edit) or retire it"
    )
}

/// `HEAD` of the checkout `dir` is in, short; `None` outside git.
pub(crate) fn head_commit(dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .no_window()
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let sha = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !sha.is_empty()).then_some(sha)
}

/// The store the daemon that started this session uses, else the default one.
pub(crate) fn store_base() -> PathBuf {
    std::env::var_os("VALK_CONTEXT")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(valkyrie_context::Store::default_base)
}

/// How an agent should run Valkyrie (`valkyrie_context::valk_command`).
pub(crate) fn valk_command() -> String {
    valkyrie_context::valk_command()
}

/// `valk context-hook <agent>`: Claude Code's, Codex's, pi's and Copilot's context hook. At session
/// start it prints the project's decisions as added context; with each prompt,
/// what the other agents in the repository are doing, when that's news. Like `valk hook` it
/// never fails and never prints anything else; outside a Valkyrie session it
/// prints nothing. It prints nothing either when the Context setting is off, or
/// with `ambient` (the copy in the user's own settings) where the session's own
/// settings already carry the hook.
///
/// The session's profile (`$VALK_PROFILE`, backlog #453) cuts it down: `lean`
/// gets a short start and nothing after, `none` nothing at all.
pub fn hook(agent: &str, ambient: bool, with_skill: bool) {
    let ours = matches!(agent, "claude" | "codex" | "pi" | "copilot")
        && std::env::var_os("VALK_SESSION").is_some()
        && !(ambient && std::env::var_os("VALK_SESSION_HOOKS").is_some());
    let mut raw = Vec::new();
    let read = std::io::stdin().take(1 << 20).read_to_end(&mut raw);
    // Drain whatever is past the limit (a huge paste), so the agent never hits
    // EPIPE writing it.
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    let profile = valkyrie_proto::ContextProfile::from_env();
    if read.is_err()
        || !ours
        || profile == valkyrie_proto::ContextProfile::None
        || !valkyrie_tui::context_enabled()
    {
        return;
    }
    // Answer only an event it names: a payload cut short or garbled gets nothing.
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return;
    };
    let cwd = payload["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok());
    let Some(cwd) = cwd else {
        return;
    };
    let Some(event) = payload["hook_event_name"].as_str() else {
        return;
    };
    let text = match (profile, event) {
        // Lean: a short start, nothing served from the log's point of view, and
        // nothing with prompts or files after it.
        (valkyrie_proto::ContextProfile::Lean, "SessionStart") => {
            let root = valkyrie_context::project::root(&cwd);
            let store = valkyrie_context::Store::new(store_base());
            valkyrie_context::inject::lean(
                &root,
                &store.load(&valkyrie_context::project::user()),
                &store.load(&root),
                valkyrie_context::inject::BUDGET,
                &valk_command(),
            )
        }
        (valkyrie_proto::ContextProfile::Lean, _) => return,
        // pi gets Claude's start after the pointer to its `valkyrie` skill
        // (backlog #389), and from then on what Claude gets (#460).
        (_, "SessionStart") => {
            let root = valkyrie_context::project::root(&cwd);
            let store = valkyrie_context::Store::new(store_base());
            let valk = valk_command();
            let mut text = if agent == "pi" {
                valkyrie_context::inject::pi_intro(&root, &valk)
            } else {
                String::new()
            };
            let habits = store.load(&valkyrie_context::project::user());
            text.push_str(&valkyrie_context::inject::habits(&habits, &valk));
            // A Claude session Valkyrie started has the `valkyrie` skill loaded
            // (`--plugin-dir`, backlog #533); a `claude` typed into a shell, Codex
            // and pi get how to propose, file and wrap in full.
            let (block, shown) = valkyrie_context::inject::laid_out(
                &root,
                &store.load(&root),
                valkyrie_context::inject::BUDGET,
                &valk,
                with_skill && !ambient,
            );
            text.push_str(&block);
            text.push_str(&valkyrie_context::inject::upstream(&root, &valk));
            text.push_str(&wiki_index(&store, &root, &valk));
            if let Some(session) = payload["session_id"].as_str().filter(|s| !s.is_empty()) {
                use valkyrie_context::served::Layer;
                let serves = shown
                    .whole
                    .iter()
                    .map(|id| (*id, Layer::Block))
                    .chain(shown.titles.iter().map(|id| (*id, Layer::Title)));
                record_served(&store, &root, session, serves);
            }
            text
        }
        (_, "UserPromptSubmit") => {
            // Matched only against what the user typed, or a backlog launch's
            // brief, which says what the task is. A task notification, another
            // agent's message or a supervisor step carries paths and log words
            // that match gotchas it has nothing to do with (backlog #540).
            let raw = payload["prompt"].as_str().unwrap_or("");
            let typed = valkyrie_context::extract::yours(raw).or_else(|| {
                let body = valkyrie_context::extract::whole_paste(raw).unwrap_or(raw.trim());
                valkyrie_context::backlog::is_brief(body).then(|| body.to_owned())
            });
            let prompt = typed.as_deref().unwrap_or("");
            let root = valkyrie_context::project::root(&cwd);
            let store = valkyrie_context::Store::new(store_base());
            let known = if typed.is_some() {
                store.load(&root)
            } else {
                Vec::new()
            };
            let skills = valkyrie_context::skill::about(prompt, &known);
            let valk = valk_command();
            let mut text = siblings().unwrap_or_default();
            for d in skills {
                if !text.is_empty() {
                    text.push('\n');
                }
                // A word match, so a hint, not a step to take first.
                text.push_str(&format!(
                    "Skill #{} “{}” may bear on this; `{valk} decisions show {}` has its steps.",
                    d.id, d.title, d.id
                ));
            }
            // Decisions the prompt bears on (ADR-0014 §3), each once a session:
            // without the agent's session id there's no telling what it had.
            // The log is read only when something matches, since this runs on
            // every prompt, and a match is added only once it's logged, else
            // every prompt after would get it again.
            let session = payload["session_id"].as_str().filter(|s| !s.is_empty());
            let none = std::collections::BTreeSet::new();
            if let Some(session) = session
                && !valkyrie_context::find::for_prompt(prompt, &known, &none).is_empty()
            {
                use valkyrie_context::served::{self, Layer};
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let had = served::had(&store.served(&root, now), session, reader().as_deref());
                let found = valkyrie_context::find::for_prompt(prompt, &known, &had);
                if record_served(
                    &store,
                    &root,
                    session,
                    found.iter().map(|d| (d.id, Layer::Prompt)),
                ) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&valkyrie_context::find::prompt_section(&found, &valk));
                }
            }
            if text.is_empty() {
                return;
            }
            text
        }
        (_, "PreToolUse") => {
            let backlog = valkyrie_proto::state_dir().join("backlog");
            let backlog = valkyrie_context::backlog::Backlog::new(backlog);
            let ui = crate::ui_work::before_edit(&payload, &cwd, crate::hook::my_item, &backlog);
            let parts: Vec<String> = [
                edit_warning(&payload, &cwd),
                file_decisions(&payload, &cwd),
                ui,
            ]
            .into_iter()
            .flatten()
            .collect();
            if parts.is_empty() {
                return;
            }
            parts.join("\n\n")
        }
        _ => return,
    };
    let out = valkyrie_context::inject::hook_output(event, &text);
    if agent != "copilot" {
        println!("{out}");
        return;
    }
    // Copilot reads a top-level `additionalContext` at session start and with each
    // prompt, and not Claude's `hookSpecificOutput` (checked live, backlog #442).
    println!("{}", serde_json::json!({ "additionalContext": text }));
}

/// The repository wiki's index (backlog #210) for a session's start, after a
/// blank line; empty without pages.
fn wiki_index(store: &valkyrie_context::Store, root: &Path, valk: &str) -> String {
    let pages = store.wiki(root);
    if pages.is_empty() {
        return String::new();
    }
    let stale = valkyrie_context::wiki::staleness(root, &pages);
    format!("\n{}", valkyrie_context::wiki::index(&pages, &stale, valk))
}

/// The tools whose file a decision's scope is matched against (ADR-0014 §2).
pub(crate) const FILE_TOOLS: &[&str] = &["Read", "Edit", "Write", "MultiEdit", "NotebookEdit"];

/// On a `Read`, `Edit` or `Write`, the decisions scoped to its file that the
/// session hasn't had (ADR-0014 §2), logged as served. The log is read only
/// when something's scoped there, since this runs on every file the agent
/// touches, and the text is added only once it's logged, as a prompt's is.
fn file_decisions(payload: &serde_json::Value, cwd: &Path) -> Option<String> {
    use valkyrie_context::{scope, served};
    let tool = payload["tool_name"].as_str()?;
    // A subagent's call carries its parent's session id: serving it there
    // would log the decisions as had by the parent, which then never sees
    // them when it edits the file itself.
    if !FILE_TOOLS.contains(&tool) || !payload["agent_id"].is_null() {
        return None;
    }
    let input = &payload["tool_input"];
    let file = input["file_path"]
        .as_str()
        .or_else(|| input["notebook_path"].as_str())
        // Copilot's `Read` names it `path`; its `Edit` is a patch (backlog #444).
        .or_else(|| input["path"].as_str())
        .or_else(|| input.as_str().and_then(patch_file))
        .filter(|f| !f.is_empty())?;
    let session = payload["session_id"].as_str().filter(|s| !s.is_empty())?;
    let (root, path) = scope::locate(Path::new(file), cwd)?;
    let store = valkyrie_context::Store::new(store_base());
    let known = store.load(&root);
    let none = std::collections::BTreeSet::new();
    if scope::for_file(&path, &known, &none).is_empty() {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let had = served::had(&store.served(&root, now), session, reader().as_deref());
    let found = scope::for_file(&path, &known, &had);
    record_served(
        &store,
        &root,
        session,
        found.iter().map(|d| (d.id, served::Layer::File)),
    )
    .then(|| scope::file_section(&path, &found, &valk_command()))
}

/// The first file a patch (Copilot's `Edit`, `*** Update File: <path>`) changes.
fn patch_file(patch: &str) -> Option<&str> {
    patch.lines().find_map(|l| {
        l.strip_prefix("*** Update File: ")
            .or_else(|| l.strip_prefix("*** Add File: "))
            .map(str::trim)
    })
}

/// A file an edit changes, and its lines there (`None`: anywhere).
pub(crate) type EditTarget = (PathBuf, Option<Vec<(u32, u32)>>);

/// The file an editing tool call changes and the lines it changes there, from
/// 1, as the file stands: where `Edit`'s and `MultiEdit`'s `old_string`s are,
/// or `None` for anywhere in it (a `Write`, or an `Edit` making the file).
/// `None` for a call that edits no file, or an edit whose text isn't there,
/// which will fail anyway.
pub(crate) fn edit_target(payload: &serde_json::Value, cwd: &Path) -> Option<EditTarget> {
    let tool = payload["tool_name"].as_str()?;
    let input = &payload["tool_input"];
    let file = input["file_path"].as_str().filter(|f| !f.is_empty())?;
    let file = cwd.join(file);
    let edits: Vec<&serde_json::Value> = match tool {
        "Write" => return Some((file, None)),
        "Edit" => vec![input],
        "MultiEdit" => input["edits"].as_array()?.iter().collect(),
        _ => return None,
    };
    if edits.iter().any(|e| e["old_string"].as_str() == Some("")) {
        return Some((file, None));
    }
    let text = std::fs::read_to_string(&file).ok()?;
    let mut lines = Vec::new();
    for e in edits {
        let Some(old) = e["old_string"].as_str() else {
            continue;
        };
        let spread = u32::try_from(old.trim_end_matches('\n').matches('\n').count()).ok()?;
        let at: Vec<usize> = text.match_indices(old).map(|(i, _)| i).collect();
        let take = if e["replace_all"].as_bool() == Some(true) {
            at.len()
        } else {
            1
        };
        for i in at.into_iter().take(take) {
            let start = u32::try_from(text[..i].matches('\n').count() + 1).ok()?;
            lines.push((start, start + spread));
        }
    }
    (!lines.is_empty()).then_some((file, Some(lines)))
}

/// Before an edit, what other live agents changed in the lines it touches
/// (backlog #348), from the daemon's last look at their worktrees. Quick to
/// give up, like `siblings`: an edit must never wait long on Valkyrie.
fn edit_warning(payload: &serde_json::Value, cwd: &Path) -> Option<String> {
    use std::time::Duration;
    let (file, lines) = edit_target(payload, cwd)?;
    let session = std::env::var("VALK_SESSION").ok()?.parse().ok()?;
    let socket = std::env::var_os("VALK_SOCKET")?;
    let frame = valkyrie_proto::codec::encode(&valkyrie_proto::ClientMsg::EditCheck {
        req: 1,
        session,
        file,
        lines,
    })
    .ok()?;
    let body =
        valkyrie_proto::ipc::exchange(Path::new(&socket), &frame, true, Duration::from_secs(1))
            .ok()?;
    match serde_json::from_slice(&body).ok()? {
        valkyrie_proto::ServerMsg::Ok {
            reply: valkyrie_proto::Reply::Text { text },
            ..
        } => Some(text).filter(|t| !t.is_empty()),
        _ => None,
    }
}

/// Logs decisions served to `session` in `root` (ADR-0014 §5), and says whether
/// it did. A failure to write is never shown to the agent; the prompt hook
/// holds back what it couldn't log, since the log is what stops repeats.
pub(crate) fn record_served(
    store: &valkyrie_context::Store,
    root: &Path,
    session: &str,
    serves: impl IntoIterator<Item = (u32, valkyrie_context::served::Layer)>,
) -> bool {
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let serves: Vec<valkyrie_context::served::Serve> = serves
        .into_iter()
        .map(|(id, layer)| valkyrie_context::served::Serve {
            session: session.to_owned(),
            id,
            layer,
            at,
        })
        .collect();
    !serves.is_empty() && store.record_served(root, &serves, at).is_ok()
}

/// The session a read from inside a Valkyrie session is served to, for the
/// serving log; `None` outside one, where it's you reading, not an agent.
pub(crate) fn reader() -> Option<String> {
    let id = std::env::var("VALK_SESSION")
        .ok()
        .filter(|s| !s.is_empty())?;
    Some(format!("valk:{id}"))
}

/// Asks the daemon what this session's agent should hear about the agents beside
/// it. Blocking, and quick to give up: a prompt must never wait long on Valkyrie.
/// A second, not less: the daemon counts a notice as told once it answers, so a
/// reply given up on under load is a notice the agent never gets (backlog #155).
fn siblings() -> Option<String> {
    use std::time::Duration;
    let session = std::env::var("VALK_SESSION").ok()?.parse().ok()?;
    let socket = std::env::var_os("VALK_SOCKET")?;
    let frame =
        valkyrie_proto::codec::encode(&valkyrie_proto::ClientMsg::Siblings { req: 1, session })
            .ok()?;
    let body = valkyrie_proto::ipc::exchange(
        std::path::Path::new(&socket),
        &frame,
        true,
        Duration::from_secs(1),
    )
    .ok()?;
    match serde_json::from_slice(&body).ok()? {
        valkyrie_proto::ServerMsg::Ok {
            reply: valkyrie_proto::Reply::Text { text },
            ..
        } => Some(text),
        _ => None,
    }
}

/// `valk handoff`: the resume of session `id` for another agent, and that session.
pub async fn handoff(
    client: &Client,
    id: valkyrie_proto::SessionId,
    summarize: bool,
) -> Result<(String, valkyrie_proto::SessionInfo)> {
    use valkyrie_context::{extract, handoff, model};
    let info = client
        .list()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .with_context(|| format!("no session {id}"))?;
    let chat = info.chat.clone().with_context(|| {
        format!(
            "session {id} has no agent transcript Valkyrie knows of (it needs Claude Code or Codex, started with valk new)"
        )
    })?;
    let jsonl =
        std::fs::read_to_string(&chat).with_context(|| format!("read {}", chat.display()))?;
    let messages = match info.kind.is_chat() {
        true => extract::chat_messages(&jsonl),
        false => extract::messages(&jsonl),
    };
    let rel = |p: &str| {
        Path::new(p)
            .strip_prefix(&info.cwd)
            .map(|r| r.display().to_string())
            .unwrap_or_else(|_| p.to_owned())
    };
    let files: Vec<String> = handoff::files(&jsonl).iter().map(|p| rel(p)).collect();
    let decisions = client.decisions(Some(info.cwd.clone())).await?;
    let summary = if info.kind.is_chat() {
        // A chat's summary is its own agent's, on its own account (#497):
        // never the small model on this login.
        match summarize && !messages.is_empty() {
            true => chat_summary(client, id, true).await.ok(),
            false => None,
        }
    } else if summarize && !messages.is_empty() {
        let prompt = handoff::summary_prompt(&messages);
        let dir = store_base();
        let asked = tokio::task::spawn_blocking(move || {
            valkyrie_proto::ensure_private_dir(&dir)?;
            model::ask(
                &model::command(handoff::SUMMARY_SYSTEM),
                &prompt,
                &dir,
                std::time::Duration::from_secs(120),
            )
        })
        .await?;
        match asked {
            Ok(text) if !text.trim().is_empty() => Some(text),
            Ok(_) => None,
            Err(e) => {
                eprintln!("no summary ({e:#}); using its last reply instead");
                None
            }
        }
    } else {
        None
    };
    let text = handoff::render(
        &handoff::Handoff {
            from: format!(
                "{} ({}, {})",
                info.name,
                info.status.agent,
                info.status.state.label()
            ),
            cwd: info.cwd.display().to_string(),
            git: git_where(&info.cwd),
            messages: &messages,
            files: &files,
            decisions: &decisions,
            summary,
        },
        handoff::BUDGET,
    );
    Ok((text, info))
}

/// A chat's summary for a move (backlog #497): its own agent's, from the
/// daemon, else its last reply, saying why.
pub async fn chat_summary(
    client: &Client,
    id: valkyrie_proto::SessionId,
    summarize: bool,
) -> Result<String> {
    if summarize {
        let (summary, fallback) = client.draft_move(id).await?;
        if let Some(why) = fallback {
            eprintln!("no summary ({why}); using its last reply instead");
        }
        anyhow::ensure!(
            !summary.trim().is_empty(),
            "the chat has no reply to take along"
        );
        return Ok(summary);
    }
    let chat = client
        .list()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .and_then(|s| s.chat)
        .with_context(|| format!("no transcript for chat {id}"))?;
    let jsonl = std::fs::read_to_string(&chat)?;
    valkyrie_context::handoff::last_reply(&valkyrie_context::extract::chat_messages(&jsonl))
        .context("the chat has no reply to take along")
}

/// `branch @ commit` of the checkout `dir` is in.
fn git_where(dir: &Path) -> Option<String> {
    let branch = std::process::Command::new("git")
        .no_window()
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())?;
    Some(match head_commit(dir) {
        Some(commit) => format!("{branch} @ {commit}"),
        None => branch,
    })
}

/// Saves a handoff where only its owner can read it, and says where.
pub fn save_handoff(text: &str, from: valkyrie_proto::SessionId) -> Result<PathBuf> {
    let dir = store_base().join("handoffs");
    valkyrie_proto::ensure_private_dir(&store_base())?;
    valkyrie_proto::ensure_private_dir(&dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    write_handoff(&dir, stamp, text, from)
}

/// A second handoff of the same session in the same second gets `-2`, and so on.
fn write_handoff(
    dir: &Path,
    stamp: u64,
    text: &str,
    from: valkyrie_proto::SessionId,
) -> Result<PathBuf> {
    let mut path = dir.join(format!("{stamp}-session-{from}.md"));
    let mut n = 1;
    let mut file = loop {
        let made = valkyrie_proto::private_file()
            .write(true)
            .create_new(true)
            .open(&path);
        match made {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                n += 1;
                path = dir.join(format!("{stamp}-session-{from}-{n}.md"));
            }
            made => break made?,
        }
    };
    std::io::Write::write_all(&mut file, text.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Backlog #557: a session handed off twice in one second is two handoffs.
    #[test]
    fn handoffs_in_the_same_second_each_get_a_file() {
        let dir = std::env::temp_dir().join(format!("valk-handoffs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = write_handoff(&dir, 7, "one", 1).unwrap();
        let second = write_handoff(&dir, 7, "two", 1).unwrap();
        assert_eq!(std::fs::read_to_string(first).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(second).unwrap(), "two");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copilot_patch_names_its_file() {
        let patch = "*** Begin Patch\n*** Update File: /r/src/calc.py\n@@\n-a\n+b\n*** End Patch";
        assert_eq!(patch_file(patch), Some("/r/src/calc.py"));
        assert_eq!(
            patch_file("*** Begin Patch\n*** Add File: new.rs\n+x"),
            Some("new.rs")
        );
        assert_eq!(patch_file("no header"), None);
    }

    /// Backlog #348: an edit's lines are where its text is in the file as it
    /// stands, every place for `replace_all`, each of a `MultiEdit`'s; a
    /// `Write` is anywhere, and text that isn't there is no edit.
    #[test]
    fn an_edit_is_placed_by_its_text() {
        let dir = std::env::temp_dir().join(format!("valk-edit-target-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "one\ntwo\nthree\ntwo\nfive\n").unwrap();
        let at = |tool: &str, input: serde_json::Value| {
            edit_target(
                &serde_json::json!({"tool_name": tool, "tool_input": input}),
                &dir,
            )
            .map(|(f, l)| (f.strip_prefix(&dir).unwrap().to_owned(), l))
        };
        let file = PathBuf::from("a.rs");
        assert_eq!(
            at(
                "Edit",
                serde_json::json!({"file_path": "a.rs", "old_string": "two\nthree\n"})
            ),
            Some((file.clone(), Some(vec![(2, 3)])))
        );
        assert_eq!(
            at(
                "Edit",
                serde_json::json!({"file_path": "a.rs", "old_string": "two", "replace_all": true})
            ),
            Some((file.clone(), Some(vec![(2, 2), (4, 4)])))
        );
        assert_eq!(
            at(
                "MultiEdit",
                serde_json::json!({"file_path": "a.rs",
                    "edits": [{"old_string": "one"}, {"old_string": "five"}, {"old_string": "nope"}]})
            ),
            Some((file.clone(), Some(vec![(1, 1), (5, 5)])))
        );
        assert_eq!(
            at(
                "Write",
                serde_json::json!({"file_path": "new.rs", "content": "x"})
            ),
            Some((PathBuf::from("new.rs"), None))
        );
        assert_eq!(
            at(
                "Edit",
                serde_json::json!({"file_path": "a.rs", "old_string": "nope"})
            ),
            None
        );
        assert_eq!(at("Read", serde_json::json!({"file_path": "a.rs"})), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #63: an empty habit list must suggest recording a habit, not a project
    /// decision, and the habit it suggests must be one `valk decide --user` takes.
    #[test]
    fn an_empty_list_hints_at_the_scope_it_lists() {
        let user = empty_hint(&valkyrie_context::project::user());
        assert!(user.contains("your habits"), "{user}");
        assert!(user.contains("valk decide --user -k policy"), "{user}");
        let body = "template: ship\nuntil: pr";
        assert!(user.contains("'template: ship' 'until: pr'"), "{user}");
        assert!(
            valkyrie_context::policy::check(body, true).is_ok(),
            "the suggested habit must be accepted"
        );

        let project = empty_hint(Path::new("/src/app"));
        assert!(project.contains("/src/app"), "{project}");
        assert!(
            project.contains("`valk decide \"<title>\" \"<why>\"`"),
            "{project}"
        );
        assert!(!project.contains("--user"), "{project}");
    }
}
