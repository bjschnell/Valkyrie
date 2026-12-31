//! What a push says: who wants what, in a title a lock screen can hold.

use super::*;
use valkyrie_proto::AgentStatus;

fn waiting(agent: &str, state: AgentState, ask: Option<AskKind>) -> QueueItem {
    QueueItem {
        holds: 0,
        session: 7,
        name: "proj".into(),
        auto_name: false,
        cwd: "/".into(),
        status: AgentStatus {
            agent: agent.into(),
            state,
            ask,
            summary: Some("Which port?".into()),
            ..AgentStatus::default()
        },
        flag: None,
        report: None,
        wrap: None,
        work: None,
    }
}

#[test]
fn the_title_says_who_and_what() {
    use AgentState::{Blocked, NeedsInput};
    for (agent, state, ask, title, urgency) in [
        (
            "claude",
            NeedsInput,
            Some(AskKind::Question),
            "proj · Claude has a question",
            Urgency::High,
        ),
        (
            "codex",
            NeedsInput,
            Some(AskKind::Permission),
            "proj · Codex wants permission",
            Urgency::High,
        ),
        ("pi", NeedsInput, None, "proj · Pi needs you", Urgency::High),
        (
            "copilot",
            Blocked,
            None,
            "proj · Copilot stopped",
            Urgency::Normal,
        ),
        // One it has no name for goes by the session's.
        ("other", Blocked, None, "proj · stopped", Urgency::Normal),
    ] {
        let n = note(&waiting(agent, state, ask), 1);
        assert_eq!(n.title, title);
        assert_eq!(n.body, "Which port?");
        assert!(n.urgency == urgency, "{title}");
    }
}

/// With nothing said, or only a bell, the screen's last line stands in.
#[test]
fn an_agent_that_said_nothing_is_quoted_from_its_screen() {
    let mut quiet = waiting("claude", AgentState::NeedsInput, None);
    assert!(!note(&quiet, 0).from_screen);
    quiet.status.summary = None;
    assert!(note(&quiet, 0).from_screen);
    let bell = waiting("claude", AgentState::NeedsInput, Some(AskKind::Bell));
    assert!(note(&bell, 0).from_screen);
}

#[test]
fn a_long_last_line_is_cut_between_characters() {
    assert_eq!(last_line("one\nProceed? \n ───\n").unwrap(), "Proceed?");
    assert_eq!(last_line("───\n\n"), None);
    let cut = last_line(&"é".repeat(200)).unwrap();
    assert_eq!(cut, "é".repeat(160) + "…");
}
