//! Turning local only on stops cloud work in flight and nothing else
//! (local-only-mode, Turning it on stops cloud work in flight [S4]).

use super::orchestra_run::{RUN, row};
use super::orchestra_send::{assign, orch_ai};
use super::*;
use crate::core::ai::{
    EngineState, Status,
    chat::{
        Entry,
        engine::{Availability, StreamEvent},
    },
    config::{Assignment, Task},
    orchestra::{event::OrchestraEvent, worker::WorkerStatus},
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

/// The live runs `effects` hand the new roster to, with the engine the
/// roster gives `task`.
fn refreshed(effects: &[Effect]) -> Vec<(PaneId, Availability)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::OrchLocalOnly { pane, roster, .. } => {
                Some((*pane, roster.get(Task::Orchestrate).clone()))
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

// C1: the sweep of workers is the run manager's, over its own slots; the app
// hands every live run the roster of the save, and no worker row decides.
#[test]
fn every_live_run_gets_the_roster_of_the_save() {
    let mut a = run_of(&[(1, "codex", "gpt-5", WorkerStatus::Running)]);
    let effects = save(&mut a, true);
    let runs = refreshed(&effects);
    assert_eq!(runs.len(), 1, "{effects:?}");
    assert_eq!(runs[0].0, chat_id());
}

#[test]
fn a_pane_without_a_run_gets_no_roster() {
    let mut a = streaming("llama3:8b");
    assert!(refreshed(&save(&mut a, true)).is_empty());
}

/// A claude coordinator streaming a turn, with an ollama worker running.
fn coordinating() -> App {
    let (mut a, _turn) = super::orchestra_run::running();
    a.update(worker_row(1, "ollama", "llama3:8b", WorkerStatus::Running));
    a
}

const RUN_NOTICE: &str = "run cancelled: its coordinator claude is off while local only is on";

// Design B: a coordinator on a refused engine ends the whole run, its local
// workers included, with one notice and no line per worker.
#[test]
fn a_cloud_coordinator_cancels_the_whole_run_with_one_notice() {
    let mut a = coordinating();
    assert!(chat_of(&a).orch_run().is_some());
    let effects = save(&mut a, true);
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(refreshed(&effects).is_empty(), "{effects:?}");
    assert!(chat_of(&a).run_cancelled(RUN));
    assert_eq!(chat_of(&a).phase(), Phase::Idle);
    assert!(said(&a, RUN_NOTICE));
    assert!(!said(&a, "local only is on: the claude turn was stopped"));
    // The run manager ends the run: its `Ended` frees the pane (Ctrl+O).
    a.update(super::orchestra_run::event(OrchestraEvent::Ended {
        run: RUN,
    }));
    assert!(chat_of(&a).orch_run().is_none());
}

// A coordinator turn already over, on an engine that is refused now, ends the
// run too: nothing could continue it.
#[test]
fn a_run_whose_idle_coordinator_is_cloud_is_cancelled() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = super::orchestra_send::orch_app_with(ai);
    super::orchestra_send::toggle(&mut a);
    a.update(worker_row(1, "ollama", "llama3:8b", WorkerStatus::Running));
    let effects = save(&mut a, true);
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(said(&a, RUN_NOTICE));
}

// A parked continuation of the cancelled run never fires.
#[test]
fn a_parked_continuation_of_the_cancelled_run_is_dropped() {
    use crate::core::ai::orchestra::event::Continuation;
    let mut a = coordinating();
    a.update(super::orchestra_run::event(OrchestraEvent::Continue(
        Continuation {
            run: RUN,
            turn: 2,
            max: 5,
            text: "next".into(),
        },
    )));
    assert!(chat_of(&a).continue_pending());
    save(&mut a, true);
    assert!(!chat_of(&a).continue_pending());
}

// A local coordinator keeps its run: the run manager gets the roster and
// stops the workers on refused engines; local workers are not named.
#[test]
fn a_local_coordinator_with_mixed_workers_is_swept_not_cancelled() {
    let mut a = run_of(&[
        (1, "codex", "gpt-5", WorkerStatus::Running),
        (2, "ollama", "llama3:8b", WorkerStatus::Running),
    ]);
    let effects = save(&mut a, true);
    assert_eq!(refreshed(&effects).len(), 1, "{effects:?}");
    assert!(
        !effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(chat_of(&a).orch_run().is_some());
}

// W4: the policy stop drops no parked send and opens no issue draft.
#[test]
fn the_policy_stop_keeps_a_parked_send() {
    let mut a = streaming(CLOUD);
    a.waiting_sends.push((chat_id(), "later".into()));
    save(&mut a, true);
    assert_eq!(a.waiting_sends, vec![(chat_id(), "later".to_owned())]);
    assert!(a.menu.is_none(), "no issue draft opened the menu");
}

// C2: a summary on a cloud engine sets no request engine; it is still stopped.
#[test]
fn a_summary_on_a_cloud_model_is_stopped() {
    use super::chat_notes::{PROJECT, with_answer};
    let mut a = with_answer(true, "We use Axum.");
    a.ai.set(
        Task::Chat,
        Assignment {
            engine: Some("ollama".into()),
            model: Some(CLOUD.into()),
        },
    );
    a.update(ollama());
    a.update(AppEvent::Memory(
        crate::core::ai::memory::port::MemReply::Project {
            pane: chat_id(),
            epoch: 0,
            result: Ok(PROJECT.into()),
        },
    ));
    let sent = press(&mut a, "s");
    assert!(
        sent.iter().any(|e| matches!(e, Effect::ChatSend { .. })),
        "{sent:?}"
    );
    assert_eq!(chat_of(&a).in_flight_target().0, "ollama");
    let effects = save(&mut a, true);
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert_eq!(chat_of(&a).phase(), Phase::Idle);
    assert!(said(&a, NOTICE));
}

// An orchestrator turn in flight whose first run event has not reached the app
// is a run turn too: on a refused engine it cancels with the run notice.
#[test]
fn an_orchestrator_turn_with_no_run_event_yet_is_cancelled_with_the_run_notice() {
    let (mut a, _turn) = super::orchestra_run::running();
    assert!(chat_of(&a).orch_run().is_none());
    let effects = save(&mut a, true);
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(said(&a, RUN_NOTICE));
}

// The run cancel of the policy keeps a parked send and opens no issue draft.
#[test]
fn the_run_cancel_of_the_policy_keeps_a_parked_send() {
    let mut a = coordinating();
    a.waiting_sends.push((chat_id(), "later".into()));
    save(&mut a, true);
    assert_eq!(a.waiting_sends, vec![(chat_id(), "later".to_owned())]);
    assert!(a.menu.is_none());
}

// The policy cancel of a run that waited for the reply says one line, now and
// after `Ended`: the run notice, not the toggle one.
#[test]
fn a_run_waiting_for_the_reply_is_cancelled_with_the_run_notice_only() {
    let mut a = coordinating();
    a.panes
        .get_mut(&chat_id())
        .and_then(PaneState::chat_mut)
        .unwrap()
        .set_waiting_run(Some(RUN));
    save(&mut a, true);
    a.update(super::orchestra_run::event(OrchestraEvent::Ended {
        run: RUN,
    }));
    assert!(said(&a, RUN_NOTICE));
    let waits = chat_of(&a)
        .entries()
        .iter()
        .filter(|e| matches!(e, Entry::System(s) if s.starts_with("run no longer waits")))
        .count();
    assert_eq!(waits, 0);
}
