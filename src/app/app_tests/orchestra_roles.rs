//! A model per orchestrator role (#765): the coordinator's turn and the roster
//! the app sends.

use super::chat_live::{ask, chat_of};
use super::orchestra_send::{orch_ai, orch_app_with, toggle};
use super::*;
use crate::core::ai::{
    chat::Entry,
    chat::engine::{ChatRequest, OrchSend},
    config::Task,
};

fn with(task: Task, engine: &str, model: &str) -> AiConfig {
    let mut ai = orch_ai();
    ai.set(
        task,
        crate::core::ai::config::Assignment {
            engine: Some(engine.to_owned()),
            model: Some(model.to_owned()),
        },
    );
    ai
}

/// The turn an ORCH pane sends for `ai`, with the transcript's system lines.
fn turn(ai: AiConfig) -> (ChatRequest, OrchSend, Vec<String>) {
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let [.., Effect::OrchestrateSend { request, orch, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    let lines = (chat_of(&a).entries().iter())
        .filter_map(|e| match e {
            Entry::System(line) => Some(line.clone()),
            _ => None,
        })
        .collect();
    (request.clone(), orch.as_ref().clone(), lines)
}

#[test]
fn the_coordinator_turn_runs_on_its_own_model() {
    let (request, orch, _) = turn(with(Task::Coordinator, "claude", "coordinator-role"));
    assert_eq!(request.model.as_deref(), Some("coordinator-role"));
    assert!(orch.roster.owns(Task::Coordinator));
}

#[test]
fn without_the_key_the_coordinator_runs_on_orchestrate() {
    let (request, orch, lines) = turn(orch_ai());
    let want = orch_ai().resolve(Task::Orchestrate).0;
    assert_eq!(request.model, want.model);
    assert!(!orch.roster.owns(Task::Coordinator));
    assert!(!lines.iter().any(|l| l.starts_with("coordinator: ")));
}

#[test]
fn an_unusable_coordinator_model_is_said_and_orchestrate_answers() {
    let (request, _, lines) = turn(with(Task::Coordinator, "nosuch", "x"));
    assert_eq!(request.model, orch_ai().resolve(Task::Orchestrate).0.model);
    assert!(
        lines.iter().any(|l| l.starts_with("coordinator: ")),
        "{lines:?}"
    );
}

#[test]
fn an_orchestrating_pane_names_the_coordinator_model() {
    let mut a = orch_app_with(with(Task::Coordinator, "claude", "coordinator-role"));
    assert_eq!(a.status_right(), "ollama \u{203a} llama3:8b");
    toggle(&mut a);
    assert_eq!(a.status_right(), "claude \u{203a} coordinator-role");
}
