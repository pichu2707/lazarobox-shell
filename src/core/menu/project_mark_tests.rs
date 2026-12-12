//! The task-row mark of a chat whose project rule refuses the engine
//! (project-engine-policy, Menu task-row mark).

use super::ai_tests::{machine, press, value_of};
use super::*;
use crate::core::ai::config::{Assignment, Task};

fn claude_general() -> AiConfig {
    let mut ai = AiConfig::default();
    ai.set(
        Task::General,
        Assignment {
            engine: Some("claude".into()),
            model: Some("sonnet".into()),
        },
    );
    ai.set(
        Task::Code,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("llama3:8b".into()),
        },
    );
    ai
}

fn open(ai: AiConfig, project: bool) -> MenuState {
    MenuState::open(&Config::default())
        .with_ai(ai, Some(machine()))
        .with_project_local(project)
}

#[test]
fn a_cloud_row_is_marked_for_a_marked_chat_and_a_local_row_is_not() {
    let m = open(claude_general(), true);
    assert_eq!(
        value_of(&m, "general"),
        "claude › sonnet · off in this project"
    );
    assert_eq!(value_of(&m, "code"), "ollama › llama3:8b");
}

#[test]
fn no_project_rule_no_mark() {
    let m = open(claude_general(), false);
    assert_eq!(value_of(&m, "general"), "claude › sonnet");
}

#[test]
fn the_global_mark_wins_over_the_project_one() {
    let mut ai = claude_general();
    ai.set_local_only(true);
    let m = open(ai, true);
    assert_eq!(value_of(&m, "general"), "claude › sonnet · off: local only");
}

#[test]
fn turning_the_global_switch_on_in_the_draft_swaps_the_mark() {
    let mut m = open(claude_general(), true);
    m.goto("Local only");
    press(&mut m, 'l');
    assert_eq!(value_of(&m, "general"), "claude › sonnet · off: local only");
}

#[test]
fn the_assignment_is_unchanged_by_the_mark() {
    let ai = claude_general();
    let m = open(ai.clone(), true);
    assert_eq!(m.ai_draft(), ai);
}
