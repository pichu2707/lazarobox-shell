//! A model per orchestrator role (#765): the coordinator's turn and the roster
//! the app sends.

use super::chat_live::{ask, chat_id, chat_of, finish};
use super::managed_start::{assert_adopts_before, with_stopped_llamacpp};
use super::orchestra_run::{RUN, alerted, event, next_turn, row};
use super::orchestra_send::{orch_ai, orch_app_with, toggle};
use super::*;
use crate::core::ai::{
    chat::Entry,
    chat::engine::{ChatRequest, OrchSend},
    config::Task,
    orchestra::{event::OrchestraEvent, worker::WorkerStatus},
};

fn assign(ai: &mut AiConfig, task: Task, engine: &str, model: &str) {
    let assignment = crate::core::ai::config::Assignment {
        engine: Some(engine.to_owned()),
        model: Some(model.to_owned()),
    };
    ai.set(task, assignment);
}

fn with(task: Task, engine: &str, model: &str) -> AiConfig {
    let mut ai = orch_ai();
    assign(&mut ai, task, engine, model);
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

/// `ai` with `orchestrate` local.
fn local_orchestrate(mut ai: AiConfig) -> AiConfig {
    assign(&mut ai, Task::Orchestrate, "ollama", "llama3:8b");
    ai
}

#[test]
fn an_unusable_coordinator_model_is_said_and_orchestrate_answers() {
    let ai = local_orchestrate(with(Task::Coordinator, "nosuch", "x"));
    let (request, _, lines) = turn(ai);
    assert_eq!(request.model.as_deref(), Some("llama3:8b"));
    assert!(
        lines.iter().any(|l| l.starts_with("coordinator: ")),
        "{lines:?}"
    );
}

fn sent_anything(effects: &[Effect]) -> bool {
    (effects.iter()).any(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. }))
}

fn names_both_models(text: &str) {
    for part in ["coordinator: ", "absent:1b", "claude \u{203a} opus"] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn a_local_coordinator_that_is_gone_never_sends_the_turn_to_the_cloud() {
    let mut a = orch_app_with(with(Task::Coordinator, "ollama", "absent:1b"));
    toggle(&mut a);
    let effects = ask(&mut a, "go on");
    assert!(!sent_anything(&effects), "{effects:?}");
    names_both_models(&a.chat_guidance(chat_id()).unwrap_or_default());
    // Never the chat's model for a turn that cannot go.
    assert_eq!(a.status_right(), "no engine");
}

#[test]
fn a_continuation_never_moves_the_conversation_to_the_cloud() {
    let mut ai = with(Task::Coordinator, "ollama", "llama3:8b");
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let [.., Effect::OrchestrateSend { turn, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    let turn = *turn;
    assign(&mut a.ai, Task::Coordinator, "ollama", "absent:1b");
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    let effects = a.update(finish(turn));
    assert!(!sent_anything(&effects), "{effects:?}");
    let said = (chat_of(&a).entries().iter())
        .filter_map(|e| match e {
            Entry::System(line) => Some(line.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    names_both_models(&said);
}

#[test]
fn a_project_rule_holds_for_the_coordinator_turn() {
    let mut ai = local_orchestrate(with(Task::Coordinator, "claude", "coordinator-role"));
    let text = "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = true\n";
    let (_, parsed, _) = crate::core::config::Config::load_with_ai(Ok(text.to_owned()), None);
    ai.set_projects(parsed.projects().to_vec());
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let [.., Effect::OrchestrateSend { request, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(request.engine, "ollama");
}

#[test]
fn a_coordinator_that_cannot_use_tools_is_named_by_its_row() {
    let mut a = orch_app_with(with(Task::Coordinator, "claude", "coordinator-role"));
    a.tool_engines = &["ollama"];
    toggle(&mut a);
    let text = a.chat_guidance(chat_id()).unwrap_or_default();
    assert!(
        text.contains("assign another engine to coordinator"),
        "{text}"
    );
}

/// A run whose first turn ended with a worker still on it, then local only is
/// saved on.
fn local_only_over_an_idle_run(ai: AiConfig) -> (Vec<Effect>, String) {
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let [.., Effect::OrchestrateSend { turn, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    let turn = *turn;
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(finish(turn));
    let mut draft = a.ai.clone();
    draft.set_local_only(true);
    a.menu = Some(MenuState::open(&a.config).with_ai(draft, a.engines.clone()));
    a.input = InputMode::Menu;
    let effects = a.update(AppEvent::ConfigSaved);
    (effects, format!("{:?}", chat_of(&a).entries()))
}

#[test]
fn local_only_cancels_the_run_of_a_cloud_coordinator_over_a_local_orchestrate() {
    let mut ai = local_orchestrate(with(Task::Coordinator, "claude", "coordinator-role"));
    ai.orchestrator.acknowledged = true;
    let (_, said) = local_only_over_an_idle_run(ai);
    assert!(said.contains("its coordinator claude is off"), "{said}");
}

#[test]
fn local_only_keeps_the_run_of_a_local_coordinator_over_a_cloud_orchestrate() {
    let mut ai = with(Task::Coordinator, "ollama", "llama3:8b");
    ai.orchestrator.acknowledged = true;
    let (effects, said) = local_only_over_an_idle_run(ai);
    assert!(!said.contains("run cancelled"), "{said}");
    let swept = effects
        .iter()
        .any(|e| matches!(e, Effect::OrchLocalOnly { .. }));
    assert!(swept, "{effects:?}");
}

#[test]
fn the_failure_picker_opens_on_the_row_the_worker_runs_on() {
    let (mut a, _) = alerted();
    let OrchestraEvent::Worker(mut failed) = row(RUN, 1, WorkerStatus::Failed) else {
        panic!("a worker row");
    };
    failed.row = Task::RiskLens;
    a.update(event(OrchestraEvent::Worker(failed)));
    a.update(key('m'));
    let text = a.chat_guidance(chat_id()).unwrap_or_default();
    assert!(text.starts_with("Model for risk-lens"), "{text}");
}

#[test]
fn a_coordinator_local_model_is_adopted_by_the_turn() {
    let mut a = orch_app_with(orch_ai());
    a.tool_engines = &["claude", "ollama", "llamacpp"];
    with_stopped_llamacpp(&mut a, Task::Coordinator, "q", &["/m/q.gguf"]);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_adopts_before(&effects, |e| matches!(e, Effect::OrchestrateSend { .. }));
}

#[test]
fn an_orchestrating_pane_names_the_coordinator_model() {
    let mut a = orch_app_with(with(Task::Coordinator, "claude", "coordinator-role"));
    assert_eq!(a.status_right(), "ollama \u{203a} llama3:8b");
    toggle(&mut a);
    assert_eq!(a.status_right(), "claude \u{203a} coordinator-role");
}
