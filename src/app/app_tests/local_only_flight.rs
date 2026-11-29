//! Turning local only on stops cloud work in flight and nothing else
//! (local-only-mode, Turning it on stops cloud work in flight [S4]).

use super::orchestra_run::{RUN, row};
use super::orchestra_send::{assign, orch_ai};
use super::*;
use crate::core::ai::{
    EngineState, Status,
    chat::{Entry, engine::StreamEvent},
    config::{Assignment, Task},
    orchestra::worker::WorkerStatus,
};

const CLOUD: &str = "gpt-oss:120b-cloud";
const NOTICE: &str = "local only is on: the ollama turn was stopped";

fn chat_id() -> PaneId {
    id2()
}

fn chat_of(a: &App) -> &ChatState {
    match a.pane_view(chat_id()) {
        Some(PaneView::Chat(chat)) => chat,
        _ => panic!("pane 2 is not a chat"),
    }
}

fn ollama() -> AppEvent {
    AppEvent::EnginesDetected(Detection {
        engines: vec![EngineState {
            id: "ollama",
            status: Status::Available,
            models: vec!["llama3:8b".to_owned(), CLOUD.to_owned()],
            version: None,
            model_labels: Vec::new(),
            diagnostics: Default::default(),
            binary: None,
        }],
        ..Default::default()
    })
}

fn config(model: &str) -> AiConfig {
    let mut ai = AiConfig::default();
    ai.set(
        Task::Chat,
        Assignment {
            engine: Some("ollama".into()),
            model: Some(model.into()),
        },
    );
    ai
}

/// A chat on ollama / `model` with a turn streaming.
fn streaming(model: &str) -> App {
    let mut a = launched(80, 25).with_ai(config(model));
    a.update(AppEvent::EnginesDetected(match ollama() {
        AppEvent::EnginesDetected(d) => d,
        _ => unreachable!(),
    }));
    press(&mut a, "c");
    a.update(AppEvent::PromptReady(
        chat_id(),
        crate::core::ai::chat::prompts::Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    ));
    a.chat_type(chat_id(), "hello");
    let sent = a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    let Some(Effect::ChatSend { turn, .. }) = sent
        .iter()
        .find(|e| matches!(e, Effect::ChatSend { .. }))
        .cloned()
    else {
        panic!("expected a ChatSend, got {sent:?}");
    };
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Delta("partial".into()),
    ));
    assert_eq!(chat_of(&a).phase(), Phase::Streaming);
    a
}

/// The menu saves the current config with local only turned `on`.
fn save(a: &mut App, on: bool) -> Vec<Effect> {
    let mut draft = a.ai.clone();
    draft.set_local_only(on);
    a.menu = Some(MenuState::open(&a.config).with_ai(draft, a.engines.clone()));
    a.input = InputMode::Menu;
    a.update(AppEvent::ConfigSaved)
}

fn said(a: &App, line: &str) -> bool {
    chat_of(a)
        .entries()
        .iter()
        .any(|e| matches!(e, Entry::System(s) if s == line))
}

#[test]
fn a_streaming_cloud_model_turn_is_cancelled_with_a_notice() {
    let mut a = streaming(CLOUD);
    let effects = save(&mut a, true);
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert_eq!(chat_of(&a).phase(), Phase::Idle);
    assert!(said(&a, NOTICE));
}

#[test]
fn a_streaming_local_turn_goes_on() {
    let mut a = streaming("llama3:8b");
    let effects = save(&mut a, true);
    assert!(
        !effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert_eq!(chat_of(&a).phase(), Phase::Streaming);
    assert!(!said(&a, NOTICE));
}

#[test]
fn a_save_that_leaves_the_mode_on_or_turns_it_off_stops_nothing() {
    let mut a = streaming(CLOUD);
    let effects = save(&mut a, false);
    assert!(
        !effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert_eq!(chat_of(&a).phase(), Phase::Streaming);
    // On, then saved again unchanged: only the change of the mode stops work.
    a.ai.set_local_only(true);
    let effects = save(&mut a, true);
    assert!(
        !effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert_eq!(chat_of(&a).phase(), Phase::Streaming);
}

#[test]
fn turning_it_off_restarts_nothing_and_keeps_the_stopped_turn_as_it_was() {
    let mut a = streaming(CLOUD);
    save(&mut a, true);
    let before = chat_of(&a).entries().len();
    let effects = save(&mut a, false);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::ChatSend { .. } | Effect::ChatCompact { .. })),
        "{effects:?}"
    );
    assert_eq!(chat_of(&a).phase(), Phase::Idle);
    assert_eq!(chat_of(&a).entries().len(), before);
}

fn worker_row(id: u32, engine: &str, model: &str, status: WorkerStatus) -> AppEvent {
    let mut event = row(RUN, id, status);
    if let crate::core::ai::orchestra::event::OrchestraEvent::Worker(row) = &mut event {
        row.engine = engine.into();
        row.model = Some(model.into());
    }
    super::orchestra_run::event(event)
}

fn stops(effects: &[Effect]) -> Vec<u32> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::OrchStopWorker { worker, run, pane } => {
                assert_eq!((*run, *pane), (RUN, chat_id()));
                Some(worker.0)
            }
            _ => None,
        })
        .collect()
}

/// A run whose coordinator is local, with the workers `rows`.
fn run_of(rows: &[(u32, &str, &str, WorkerStatus)]) -> App {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    assign(&mut ai, Task::Orchestrate, "ollama", Some("llama3:8b"));
    let mut a = super::orchestra_send::orch_app_with(ai);
    super::orchestra_send::toggle(&mut a);
    for (id, engine, model, status) in rows {
        a.update(worker_row(*id, engine, model, *status));
    }
    a
}

#[test]
fn running_and_queued_cloud_workers_are_stopped_and_local_ones_go_on() {
    let mut a = run_of(&[
        (1, "codex", "gpt-5", WorkerStatus::Running),
        (2, "ollama", "llama3:8b", WorkerStatus::Running),
        (3, "claude", "opus", WorkerStatus::Queued),
        (4, "ollama", CLOUD, WorkerStatus::Running),
        (5, "codex", "gpt-5", WorkerStatus::Done),
    ]);
    let effects = save(&mut a, true);
    assert_eq!(stops(&effects), vec![1, 3, 4], "{effects:?}");
}

#[test]
fn a_run_with_only_local_workers_is_left_alone() {
    let mut a = run_of(&[(1, "ollama", "llama3:8b", WorkerStatus::Running)]);
    assert_eq!(stops(&save(&mut a, true)), Vec::<u32>::new());
}
