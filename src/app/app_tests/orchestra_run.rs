//! The run of an orchestrating pane as the app sees it (agent-orchestrator
//! D1, D5): the run manager's events, the failure alert and its keys, and
//! the run's lifetime; the alert is drawn above the composer.

use super::chat_live::{
    ask, chat_id, chat_of, code, composer, ctrl, delta, finish, plain, ready_app, repeat, type_text,
};
use super::orchestra_notice::NOTICE;
use super::orchestra_send::{orch_ai, orch_app_with, toggle};
use super::orchestra_toggle::screen;
use super::*;
use crate::app::orchestra::OrchHint;
use crate::core::ai::{
    chat::{Entry, OrchAlert},
    config::Task,
    orchestra::{
        RunId, WorkerId,
        changes::Disclosure,
        event::{Continuation, Degrade, OrchestraEvent, WorkerRow, shared_engine_notice},
        ledger::{Handoff, Unit, Verdict},
        run::UserChoice,
        worker::{ErrorClass, WorkerStatus},
    },
};

pub(super) const RUN: RunId = RunId(7);

/// An orchestrating pane whose notice was accepted earlier, its first
/// orchestrator turn in flight; returns the turn.
pub(super) fn running() -> (App, u64) {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let turn = match ask(&mut a, "plan it").as_slice() {
        [.., Effect::OrchestrateSend { turn, .. }] => *turn,
        other => panic!("an orchestrator turn: {other:?}"),
    };
    (a, turn)
}

pub(super) fn event(event: OrchestraEvent) -> AppEvent {
    AppEvent::Orchestra(chat_id(), event)
}

pub(super) fn row(run: RunId, id: u32, status: WorkerStatus) -> OrchestraEvent {
    OrchestraEvent::Worker(WorkerRow {
        run,
        id: WorkerId(id),
        kind: Task::Review,
        row: Task::Review,
        engine: "codex".into(),
        model: Some("gpt-5".into()),
        status,
        elapsed: None,
        usage: None,
        partial: false,
        overridden: false,
        inherited: false,
        clarifying: None,
        split: false,
    })
}

// Never silent: a `y` that reached no wait (the worker ended first) is said.
#[test]
fn a_lost_answer_is_said_in_the_transcript() {
    let (mut a, _) = running();
    a.update(event(OrchestraEvent::AnswerLost));
    let said = a
        .panes
        .get(&chat_id())
        .and_then(PaneState::chat_state)
        .unwrap()
        .entries()
        .iter()
        .any(|entry| format!("{entry:?}").contains("your answer was not applied"));
    assert!(said);
}

// Spec (configuration): the run limits of `[ai.orchestrator]` travel with the
// orchestrator turn that starts the run.
#[test]
fn the_configured_run_limits_go_with_the_orchestrator_turn() {
    let mut ai = orch_ai();
    ai.orchestrator.max_parallel = 3;
    ai.orchestrator.max_workers = 5;
    ai.orchestrator.run_timeout_mins = 2;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let [.., Effect::OrchestrateSend { orch, .. }] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    let limits = orch.limits;
    assert_eq!((limits.parallel, limits.workers), (3, 5));
    assert_eq!(limits.wall, std::time::Duration::from_secs(120));
}

// Spec (agent-orchestrator, Wall clock): the run that reached its limit says
// so, with the limit named; the stale run of another one stays quiet.
#[test]
fn a_run_that_reached_its_wall_clock_says_which_limit() {
    let said = |a: &App| {
        let chat = a.panes.get(&chat_id()).and_then(PaneState::chat_state);
        let text = format!("{:?}", chat.unwrap().entries());
        text.contains("run_timeout_mins (60)")
    };
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    let after = std::time::Duration::from_secs(3600);
    a.update(event(OrchestraEvent::Expired {
        run: RunId(3),
        after,
    }));
    assert!(!said(&a));
    a.update(event(OrchestraEvent::Expired { run: RUN, after }));
    assert!(said(&a));
}

pub(super) fn handed_off(verdict: Verdict) -> OrchestraEvent {
    OrchestraEvent::Handoff {
        run: RUN,
        handoff: Box::new(Handoff {
            run: RUN,
            unit: Unit::Worker(WorkerId(2)),
            kind: Task::Review,
            engine: "codex".into(),
            model: None,
            status: WorkerStatus::Done,
            verdict,
            reason: "drifted to the UI".into(),
            done: "none".into(),
            left: "none".into(),
            decisions: "none".into(),
            audit: None,
            extra: String::new(),
            clarification: String::new(),
            trail: Default::default(),
        }),
    }
}

// Spec (orchestrator-handoffs, Verdict stored): an off_course or blocked
// verdict shows in the transcript with its reason; the others stay quiet.
#[test]
fn an_off_course_or_blocked_handoff_is_shown_in_the_transcript() {
    let said = |a: &App| {
        let chat = a.panes.get(&chat_id()).and_then(PaneState::chat_state);
        format!("{:?}", chat.unwrap().entries())
    };
    let (mut a, _) = running();
    for quiet in [Verdict::OnCourse, Verdict::Unknown] {
        a.update(event(handed_off(quiet)));
        assert!(!said(&a).contains("drifted"), "{quiet:?}");
    }
    for loud in [Verdict::OffCourse, Verdict::Blocked] {
        a.update(event(handed_off(loud)));
        let text = said(&a);
        assert!(
            text.contains(&format!(
                "worker 2 review {}: drifted to the UI",
                loud.label()
            )),
            "{text}"
        );
    }
}

// Spec (A missing handoff gets a fallback): the transcript says which workers
// lazarobox wrote a handoff for.
#[test]
fn the_handoffs_lazarobox_filled_in_are_named_in_the_transcript() {
    let (mut a, _) = running();
    a.update(event(OrchestraEvent::Filled {
        run: RUN,
        workers: vec![WorkerId(2), WorkerId(3)],
    }));
    let chat = a.panes.get(&chat_id()).and_then(PaneState::chat_state);
    let text = format!("{:?}", chat.unwrap().entries());
    assert!(
        text.contains("no handoff from the orchestrator for workers 2, 3"),
        "{text}"
    );
}

pub(super) fn halted(run: RunId, text: &str) -> OrchestraEvent {
    OrchestraEvent::Halted {
        run,
        worker: WorkerId(1),
        class: ErrorClass::Other,
        text: text.into(),
    }
}

/// A run whose worker 1 failed with `409 conflict: session busy`.
pub(super) fn alerted() -> (App, u64) {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(row(RUN, 1, WorkerStatus::Failed)));
    assert_eq!(
        a.update(event(halted(RUN, "409 conflict: session busy"))),
        vec![]
    );
    (a, turn)
}

pub(super) fn decide(choice: UserChoice) -> Effect {
    Effect::OrchDecide {
        pane: chat_id(),
        run: RUN,
        choice,
        ceiling: crate::core::ai::tools::registry::FamilySet::LEGACY
            .with(crate::core::ai::tools::registry::Family::IssueDraft),
    }
}

pub(super) fn alert(a: &App) -> Option<&OrchAlert> {
    chat_of(a).orch_alert()
}

// agent-orchestrator / Error shown as it came: the alert holds the provider
// message exactly as it came, with the worker and the class.
#[test]
fn a_failure_shows_its_alert_with_the_error_as_it_came() {
    let (a, _) = alerted();
    assert_eq!(
        alert(&a),
        Some(&OrchAlert {
            run: RUN,
            worker: WorkerId(1),
            class: ErrorClass::Other,
            text: "409 conflict: session busy".into(),
        })
    );
    assert_eq!(chat_of(&a).orch_run(), Some(RUN));
}

// chat-pane / Alert persists: time, sibling rows and the orchestrator's own
// output leave the alert as it was.
#[test]
fn the_alert_stays_through_time_and_other_output() {
    let (mut a, turn) = alerted();
    let before = alert(&a).cloned();
    a.update(AppEvent::AnimTick);
    a.update(event(row(RUN, 2, WorkerStatus::Running)));
    a.update(event(row(RUN, 2, WorkerStatus::Done)));
    a.update(delta(turn, "waiting for you"));
    a.update(AppEvent::MemoryTick);
    assert_eq!(alert(&a).cloned(), before);
    assert!(before.is_some());
}

// modal-input / Retry key: `r` with an empty composer asks the run manager
// to relaunch the worker; the alert is answered.
#[test]
fn r_retries_the_failed_worker() {
    let (mut a, _) = alerted();
    assert_eq!(a.update(key('r')), vec![decide(UserChoice::Retry)]);
    assert_eq!(alert(&a), None);
    assert_eq!(composer(&a), "", "the key was not typed");
    assert_eq!(chat_of(&a).orch_run(), Some(RUN), "the run goes on");
}

// modal-input / Cancel keys: `c` or Esc cancels the run.
#[test]
fn c_or_esc_cancels_the_run() {
    for cancel in [key('c'), plain(KeyCode::Esc)] {
        let (mut a, _) = alerted();
        assert_eq!(a.update(cancel), vec![decide(UserChoice::Cancel)]);
        assert_eq!(alert(&a), None);
        assert_eq!(composer(&a), "");
        // The run is over once its `Ended` comes.
        a.update(event(OrchestraEvent::Ended { run: RUN }));
        assert_eq!(chat_of(&a).orch_run(), None);
    }
}

// modal-input / Failure alert keys (key audit, 2026-10-29): with text in the
// composer the letters are typed, never taken as an answer.
#[test]
fn letters_typed_into_a_message_never_answer_the_alert() {
    let (mut a, _) = alerted();
    type_text(&mut a, "a");
    for typed in ['r', 'c'] {
        assert_eq!(a.update(key(typed)), vec![]);
    }
    assert_eq!(composer(&a), "arc");
    assert!(alert(&a).is_some(), "still shown");
}

// modal-input / Failure alert keys: other keys do not answer the alert, and
// a held or modified letter does not either.
#[test]
fn other_keys_do_not_answer_the_alert() {
    let (mut a, _) = alerted();
    let effects = a.update(key('x'));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::OrchDecide { .. })),
        "{effects:?}"
    );
    a.update(plain(KeyCode::Backspace));
    a.update(repeat(KeyCode::Char('r'), KeyModifiers::NONE));
    a.update(code(KeyCode::Char('c'), KeyModifiers::ALT));
    assert!(alert(&a).is_some(), "still shown");
}

// modal-input / Ctrl+C: it cancels the orchestrator turn and the run, alert
// or not, as the chat cancel always did.
#[test]
fn ctrl_c_cancels_the_turn_and_the_run_and_answers_the_alert() {
    let (mut a, _) = alerted();
    let effects = a.update(ctrl('c'));
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(!effects.contains(&decide(UserChoice::Cancel)));
    assert_eq!(alert(&a), None);
}

// modal-input / Ctrl+C: a run outlives its turn, and Ctrl+C or Esc still
// ends it once the turn is over.
#[test]
fn ctrl_c_or_esc_ends_a_run_that_outlived_its_turn() {
    for cancel in [ctrl('c'), plain(KeyCode::Esc)] {
        let (mut a, turn) = running();
        a.update(event(row(RUN, 1, WorkerStatus::Running)));
        a.update(finish(turn));
        assert_eq!(a.update(cancel), vec![Effect::ChatCancel(chat_id())]);
    }
}

// chat-pane / Toggle blocked during a run: the run lasts until its `Ended`,
// past the orchestrator turn that started it (S1e-1a L5 closed).
#[test]
fn the_run_stays_active_after_its_turn_until_it_ends() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(finish(turn));
    assert_eq!(a.orch_hint(chat_id()), Some(OrchHint::CancelRunFirst));
    assert_eq!(toggle(&mut a), vec![]);
    assert!(chat_of(&a).orch(), "the mode stays on");
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert_eq!(a.orch_hint(chat_id()), Some(OrchHint::Toggle));
    toggle(&mut a);
    assert!(!chat_of(&a).orch(), "with the run over the key works again");
}

// A replaced run ends after the new one started: its `Ended` leaves the new
// run, and the new run's alert, in place.
#[test]
fn the_end_of_another_run_leaves_the_current_one() {
    let (mut a, _) = alerted();
    let old = RunId(3);
    a.update(event(OrchestraEvent::Ended { run: old }));
    assert_eq!(chat_of(&a).orch_run(), Some(RUN));
    assert!(alert(&a).is_some());
}

// S6: events for a pane that is not a chat, or no longer exists, change
// nothing.
#[test]
fn events_of_a_pane_that_is_not_a_chat_are_dropped() {
    let mut a = ready_app();
    let shell = PaneId::FIRST;
    assert_ne!(shell, chat_id());
    for gone in [shell, PaneId::for_test(99)] {
        let events = [
            row(RUN, 1, WorkerStatus::Running),
            halted(RUN, "boom"),
            OrchestraEvent::Ended { run: RUN },
        ];
        for e in events {
            assert_eq!(a.update(AppEvent::Orchestra(gone, e)), vec![]);
        }
    }
    assert_eq!(chat_of(&a).orch_run(), None);
    assert_eq!(alert(&a), None);
}

// S6: in a pane that does not orchestrate, Esc and Ctrl+C on an idle chat
// still do nothing, and `r`/`c` are typed.
#[test]
fn an_idle_chat_keeps_its_keys() {
    let mut a = ready_app();
    assert_eq!(a.update(plain(KeyCode::Esc)), vec![]);
    assert_eq!(a.update(ctrl('c')), vec![]);
    a.update(key('r'));
    a.update(key('c'));
    assert_eq!(composer(&a), "rc");
}

// agent-orchestrator / Row follows the status; Not in history: the run's rows
// land in the chat, one per worker, and the next orchestrator turn carries
// none of them.
#[test]
fn worker_rows_follow_their_status_and_stay_out_of_the_next_turn() {
    let (mut a, turn) = running();
    for status in [
        WorkerStatus::Queued,
        WorkerStatus::Running,
        WorkerStatus::Done,
    ] {
        a.update(event(row(RUN, 1, status)));
    }
    let rows: Vec<_> = chat_of(&a)
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::Worker(row) => Some(row.status),
            _ => None,
        })
        .collect();
    assert_eq!(rows, [WorkerStatus::Done]);
    a.update(delta(turn, "all done"));
    a.update(finish(turn));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    let request = match ask(&mut a, "next").as_slice() {
        [.., Effect::OrchestrateSend { request, .. }] => request.clone(),
        other => panic!("an orchestrator turn: {other:?}"),
    };
    let sent: Vec<&str> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent, ["plan it", "all done", "next"]);
}

/// What the alert of `alerted` says.
const ALERT: &str = "run paused: worker review codex>gpt-5 failed: \
     409 conflict: session busy \u{b7} r retry \u{b7} m change model \u{b7} p change provider \u{b7} c/Esc cancel";

// chat-pane / Alert content (S1 part; the class and the change options are
// S2): the pane says the run is paused, names the worker, shows the error as
// it came and the keys that answer it.
#[test]
fn the_alert_is_drawn_with_the_worker_the_raw_error_and_its_keys() {
    let (mut a, turn) = alerted();
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(ALERT));
    insta::assert_snapshot!("orch_alert_on_screen", screen(&a));
    // Shown while the orchestrator still streams, and through other rows.
    a.update(delta(turn, "waiting for you"));
    a.update(event(row(RUN, 2, WorkerStatus::Running)));
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(ALERT));
    a.update(key('r'));
    // Answered: the alert is gone and worker 2, still running, gets the hint
    // of the cancel keys.
    let hint = a.chat_guidance(chat_id()).unwrap();
    assert!(hint.starts_with("Alt+Up/Down select a worker"), "{hint}");
}

// The alert shows the status the worker ended with, and a line break in the
// error does not break the row.
#[test]
fn the_alert_names_how_the_worker_ended_on_one_paragraph() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::TimedOut)));
    a.update(event(halted(RUN, "no answer\nin 600 s")));
    assert_eq!(
        a.chat_guidance(chat_id()).as_deref(),
        Some(
            "run paused: worker review codex>gpt-5 timed_out: no answer in 600 s \
             \u{b7} r retry \u{b7} m change model \u{b7} p change provider \u{b7} c/Esc cancel"
        )
    );
}

// With the notice still up, both are shown, in the order their keys answer:
// nothing that a key would answer is hidden.
#[test]
fn the_notice_and_the_alert_are_shown_together() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = false;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    ask(&mut a, "plan it");
    a.update(event(row(RUN, 1, WorkerStatus::Failed)));
    a.update(event(halted(RUN, "409 conflict: session busy")));
    assert_eq!(
        a.chat_guidance(chat_id()),
        Some(format!("{NOTICE} | {ALERT}"))
    );
}

// Review S2b: an answer names the run of the alert it answers, so the run
// manager never applies it to another run.
#[test]
fn the_answer_names_the_run_of_its_alert() {
    let (mut a, _) = running();
    a.update(event(row(RunId(9), 1, WorkerStatus::Failed)));
    a.update(event(halted(RunId(9), "boom")));
    assert_eq!(
        a.update(key('r')),
        vec![Effect::OrchDecide {
            pane: chat_id(),
            run: RunId(9),
            choice: UserChoice::Retry,
            ceiling: crate::core::ai::tools::registry::FamilySet::LEGACY
                .with(crate::core::ai::tools::registry::Family::IssueDraft),
        }]
    );
}

// never fail silently: a retry the run manager could not apply brings the
// alert back, says why and leaves the keys working.
#[test]
fn a_declined_retry_shows_why_and_the_alert_answers_again() {
    let (mut a, _) = alerted();
    assert_eq!(a.update(key('r')), vec![decide(UserChoice::Retry)]);
    assert_eq!(alert(&a), None);
    a.update(event(OrchestraEvent::Declined {
        run: RUN,
        worker: WorkerId(1),
        class: ErrorClass::Conflict,
        text: "409 conflict: session busy".into(),
        reason: "could not seal the previous error".into(),
    }));
    let text = a.chat_guidance(chat_id()).unwrap_or_default();
    assert!(
        text.ends_with(
            "retry failed: could not seal the previous error \u{b7} r try again \u{b7} m change model \u{b7} p change provider \u{b7} c/Esc cancel"
        ),
        "{text}"
    );
    assert!(text.contains("409 conflict: session busy"), "{text}");
    let_go();
    assert_eq!(a.update(key('r')), vec![decide(UserChoice::Retry)]);
    assert_eq!(alert(&a), None);
    assert!(
        !a.chat_guidance(chat_id())
            .unwrap_or_default()
            .contains("retry failed")
    );
}

// An answer dropped by the run manager is said in the transcript when the
// pane has no other run; the alert of a run the pane has now stays.
#[test]
fn a_dropped_answer_is_said_and_touches_no_other_run() {
    let (mut a, _) = alerted();
    let before = alert(&a).cloned();
    a.update(event(OrchestraEvent::Dropped { run: RUN }));
    assert_eq!(alert(&a).cloned(), before, "the live alert stays");
    assert_eq!(chat_of(&a).orch_run(), Some(RUN));
    assert!(said(&a, MOVED_ON), "{:?}", chat_of(&a).entries());
}

// Without a run manager the answer is told in the transcript.
#[test]
fn an_unavailable_orchestration_is_said() {
    let (mut a, _) = alerted();
    a.update(event(OrchestraEvent::Unavailable));
    assert!(
        said(
            &a,
            "orchestration is not available: your answer was not applied"
        ),
        "{:?}",
        chat_of(&a).entries()
    );
}

fn said(a: &App, line: &str) -> bool {
    (chat_of(a).entries().iter()).any(|e| matches!(e, Entry::System(l) if l == line))
}

const MOVED_ON: &str = "an earlier run already moved on: your answer was not applied";

// No silent no-op: a drop naming another run than the pane's current one is
// said too; the neutral wording keeps it from being read as part of the new one.
#[test]
fn a_dropped_answer_of_an_older_run_is_said_neutrally_in_a_newer_one() {
    let (mut a, _) = alerted();
    a.update(event(OrchestraEvent::Dropped { run: RunId(3) }));
    assert!(said(&a, MOVED_ON), "{:?}", chat_of(&a).entries());
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    a.update(event(OrchestraEvent::Dropped { run: RUN }));
    assert_eq!(
        (chat_of(&a).entries().iter())
            .filter(|e| matches!(e, Entry::System(l) if l == MOVED_ON))
            .count(),
        2
    );
}

// Review fix 2: notes belong to the alert they were raised on. Ctrl+C and
// the run's end clear them, so the next alert does not say `retry failed`.
#[test]
fn a_note_does_not_leak_into_the_next_alert() {
    let declined = |a: &mut App| {
        a.update(key('r'));
        a.update(event(OrchestraEvent::Declined {
            run: RUN,
            worker: WorkerId(1),
            class: ErrorClass::Conflict,
            text: "409 conflict: session busy".into(),
            reason: "no nonce".into(),
        }));
        let_go();
    };
    // Ctrl+C
    let (mut a, _) = alerted();
    declined(&mut a);
    a.update(ctrl('c'));
    a.update(event(halted(RUN, "409 conflict: session busy")));
    assert_eq!(chat_of(&a).orch_note(), None, "ctrl+c cleared the note");
    // The run ends.
    let (mut a, _) = alerted();
    declined(&mut a);
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert_eq!(chat_of(&a).orch_note(), None, "the end cleared the note");
    a.update(event(halted(RunId(8), "409 conflict: session busy")));
    let text = a.chat_guidance(chat_id()).unwrap_or_default();
    assert!(!text.contains("retry failed"), "{text}");
}

pub(super) fn next_turn(turn: usize) -> Continuation {
    Continuation {
        run: RUN,
        turn,
        max: 6,
        text: "LEDGER-TEXT".to_owned(),
    }
}

fn transcript(a: &App) -> String {
    let chat = a.panes.get(&chat_id()).and_then(PaneState::chat_state);
    format!("{:?}", chat.unwrap().entries())
}

fn attaches(
    effects: &[Effect],
) -> Option<(&ChatRequest, &crate::core::ai::chat::engine::OrchSend)> {
    effects.iter().find_map(|effect| match effect {
        Effect::OrchestrateSend { request, orch, .. } => Some((request, &**orch)),
        _ => None,
    })
}

// Spec (configuration, Orchestrator keys): `max_turns` and the user's goal
// travel with the orchestrator turn that starts the run.
#[test]
fn max_turns_and_the_goal_go_with_the_orchestrator_turn() {
    let mut ai = orch_ai();
    ai.orchestrator.max_turns = 7;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let (_, orch) = attaches(&effects).expect("an orchestrator turn");
    assert_eq!(orch.limits.turns, 7);
    assert_eq!((orch.goal.as_str(), orch.attach), ("plan it", None));
}

// Spec (orchestrator-handoffs, Continuation from the ledger): the turn that
// ends with work pending is followed by a turn on the same run, whose input
// is the ledger; the user is told, and a draft in the composer survives.
#[test]
fn a_continuation_arriving_before_the_turn_ends_starts_when_it_does() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    type_text(&mut a, "my draft");
    assert_eq!(
        a.update(event(OrchestraEvent::Continue(next_turn(2)))),
        vec![]
    );
    let effects = a.update(finish(turn));
    let (request, orch) = attaches(&effects).expect("the continuation turn");
    assert_eq!(orch.attach, Some(RUN));
    let last = request.messages.last().map(|m| m.content.as_str());
    assert_eq!(last, Some("LEDGER-TEXT"));
    assert!(transcript(&a).contains("orchestrator turn 2 of 6"));
    assert_eq!(composer(&a), "my draft");
}

// Spec (chat-turn-input, owner decision 4): a queued message wins over the
// planned continuation: the run's next turn carries the user's words, not
// the ledger text.
#[test]
fn a_queued_message_replaces_the_continuation_text() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    type_text(&mut a, "stop here");
    a.update(plain(KeyCode::Enter));
    let effects = a.update(finish(turn));
    let (request, orch) = attaches(&effects).expect("the run's next turn");
    assert_eq!(orch.attach, Some(RUN));
    let last = request.messages.last().map(|m| m.content.as_str());
    assert_eq!(last, Some("stop here"));
    assert!(
        !request.messages.iter().any(|m| m.content == "LEDGER-TEXT"),
        "the ledger text is not sent"
    );
    assert!(chat_of(&a).queued().is_empty());
    assert_eq!(composer(&a), "");
}

#[test]
fn a_continuation_arriving_after_the_turn_ended_starts_at_once() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(finish(turn));
    let effects = a.update(event(OrchestraEvent::Continue(next_turn(2))));
    let (_, orch) = attaches(&effects).expect("the continuation turn");
    assert_eq!(orch.attach, Some(RUN));
}

// A run that ended meanwhile (Ctrl+C) takes its parked continuation with it.
#[test]
fn an_ended_run_drops_its_parked_continuation() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    let effects = a.update(finish(turn));
    assert!(attaches(&effects).is_none(), "{effects:?}");
}

// Cancel during a continuation cancels the run as for the first turn.
#[test]
fn ctrl_c_during_a_continuation_turn_cancels_the_run() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(finish(turn));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    let effects = a.update(ctrl('c'));
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
}

// Never silent: the cap names the key.
#[test]
fn a_run_stopped_at_the_turn_cap_names_max_turns() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Stopped {
        run: RUN,
        reason: "run stopped: it took max_turns (6) orchestrator turns".to_owned(),
    }));
    assert!(transcript(&a).contains("max_turns (6)"));
}

// S7b: where a review stands is said in the transcript, never silent.
#[test]
fn a_review_line_reaches_the_transcript() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Review {
        run: RUN,
        text: "review of worker 1: the change was not reviewed".to_owned(),
    }));
    assert!(transcript(&a).contains("the change was not reviewed"));
}

fn review_line(text: &str) -> OrchestraEvent {
    OrchestraEvent::Review {
        run: RUN,
        text: text.to_owned(),
    }
}

fn blocked_receipt(n: u32, reason: &str) -> OrchestraEvent {
    let OrchestraEvent::Handoff { mut handoff, .. } = handed_off(Verdict::Blocked) else {
        unreachable!()
    };
    handoff.unit = Unit::Receipt(WorkerId(1), n);
    handoff.reason = reason.to_owned();
    OrchestraEvent::Handoff { run: RUN, handoff }
}

// A review that cannot start while the author keeps re-proposing said the same
// line over and over: the first one is visible, the repeats collapse into it.
#[test]
fn a_repeated_review_notice_prints_once_and_counts_the_repeats() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    let line = "review of worker 1 could not start: engine missing; the change goes to your batch review unreviewed";
    for _ in 0..22 {
        a.update(event(review_line(line)));
    }
    let said: Vec<_> = system_lines(&a)
        .lines()
        .filter(|l| l.contains("could not start"))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        said,
        [format!("{line} (22 times)")],
        "one line, with the count"
    );
}

// The first notice is shown as it is, and a NEW cause is a new line.
#[test]
fn a_new_review_cause_still_prints_and_the_first_notice_has_no_counter() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    let first = "review of worker 1 could not start: engine missing; the change goes to your batch review unreviewed";
    let other = "review of worker 1 could not start: no model; the change goes to your batch review unreviewed";
    a.update(event(review_line(first)));
    assert!(
        system_lines(&a).lines().any(|l| l == first),
        "{}",
        system_lines(&a)
    );
    a.update(event(review_line(other)));
    a.update(event(review_line(first)));
    let all = system_lines(&a);
    assert!(all.lines().any(|l| l == format!("{first} (2 times)")));
    assert!(all.lines().any(|l| l == other), "{all}");
    assert!(!all.contains("(2 times) (2 times)"), "{all}");
}

const COULD_NOT_START: &str = "review of worker 1 could not start: engine missing; the change goes to your batch review unreviewed";

// A repeat that comes after an unrelated line is NOT a count bump far above
// the bottom: it is printed again where the user is looking.
#[test]
fn a_repeat_after_an_unrelated_line_prints_at_the_bottom() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(review_line(COULD_NOT_START)));
    a.update(event(OrchestraEvent::Notice {
        text: "something else happened".to_owned(),
    }));
    a.update(event(review_line(COULD_NOT_START)));
    let all = system_lines(&a);
    let last = all.lines().last().unwrap();
    assert_eq!(last, format!("{COULD_NOT_START} (2 times so far)"), "{all}");
    assert_eq!(
        all.lines().filter(|l| *l == COULD_NOT_START).count(),
        1,
        "the first line stays as it was: {all}"
    );
}

// The notice and its blocked receipt come as a pair, again and again: both
// collapse, the pair stays at the bottom.
#[test]
fn a_repeated_notice_and_receipt_pair_stays_two_lines() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    for n in 1..=22 {
        a.update(event(review_line(COULD_NOT_START)));
        a.update(event(blocked_receipt(n, "no review ran")));
    }
    let all = system_lines(&a);
    let kept: Vec<_> = all
        .lines()
        .filter(|l| l.contains("could not start") || l.starts_with("handoff receipt"))
        .collect();
    // The first pair as it was; the rest are one pair with the count.
    assert_eq!(kept.len(), 4, "{all}");
    assert!(
        kept[2..].iter().all(|l| l.ends_with("(22 times)")),
        "{kept:?}"
    );
}

// The count belongs to its run: the next run's first notice is a fresh line.
#[test]
fn the_same_notice_in_a_new_run_prints_fresh() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(review_line(COULD_NOT_START)));
    a.update(event(review_line(COULD_NOT_START)));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    a.update(event(row(RunId(9), 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Review {
        run: RunId(9),
        text: COULD_NOT_START.to_owned(),
    }));
    let all = system_lines(&a);
    assert_eq!(
        all.lines().last().unwrap(),
        COULD_NOT_START,
        "a fresh line, no count: {all}"
    );
    assert!(
        all.lines()
            .any(|l| l == format!("{COULD_NOT_START} (2 times)")),
        "the old run keeps its own: {all}"
    );
}

// The blocked receipt that comes with each notice collapses too, though its
// receipt number grows.
#[test]
fn a_repeated_blocked_receipt_collapses_and_a_new_reason_prints() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    for n in 1..=5 {
        a.update(event(blocked_receipt(n, "no review ran")));
    }
    a.update(event(blocked_receipt(6, "another cause")));
    let said: Vec<_> = system_lines(&a)
        .lines()
        .filter(|l| l.starts_with("handoff receipt"))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        said,
        [
            // The first one is as it was; the privacy note the first handoff
            // brings ends its block, so the next starts a fresh line.
            "handoff receipt 1 of worker 1 blocked: no review ran",
            "handoff receipt 5 of worker 1 blocked: no review ran (5 times)",
            "handoff receipt 6 of worker 1 blocked: another cause",
        ]
    );
}

/// The worker rows of the pane, as the panel shows them.
fn worker_lines(a: &App) -> String {
    chat_of(a)
        .lines(80)
        .iter()
        .map(|l| l.text.trim_end().to_owned())
        .filter(|l| l.contains(" running"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn kind_row(id: u32, kind: Task, engine: &str, model: &str) -> OrchestraEvent {
    let OrchestraEvent::Worker(mut worker) = row(RUN, id, WorkerStatus::Running) else {
        unreachable!()
    };
    (worker.kind, worker.row) = (kind, kind);
    worker.engine = engine.into();
    worker.model = Some(model.into());
    OrchestraEvent::Worker(worker)
}

// A task row left unassigned runs on `general`, which the AI menu says with
// `(default)`: the worker row says it too. An assigned row says nothing, and
// `general` itself neither.
#[test]
fn a_worker_on_an_unassigned_task_row_says_default() {
    use crate::core::ai::config::Assignment;
    let mut ai = orch_ai();
    let on = |engine: &str, model: &str| Assignment {
        engine: Some(engine.into()),
        model: Some(model.into()),
    };
    ai.set(Task::General, on("ollama", "llama3:8b"));
    ai.set(Task::Review, on("codex", "gpt-5"));
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    ask(&mut a, "plan it");
    a.update(event(kind_row(1, Task::Simple, "ollama", "llama3:8b")));
    a.update(event(kind_row(2, Task::Review, "codex", "gpt-5")));
    a.update(event(kind_row(3, Task::General, "ollama", "llama3:8b")));
    insta::assert_snapshot!("orch_worker_default_label", worker_lines(&a));
}

fn disclosed(id: u32, what: Disclosure) -> OrchestraEvent {
    OrchestraEvent::Disclosed {
        run: RUN,
        worker: WorkerId(id),
        workers: 3,
        kind: Task::Code,
        engine: "ollama".into(),
        model: Some("qwen3".into()),
        what,
    }
}

#[test]
fn a_respawned_worker_disclosure_names_its_original_brief() {
    let (mut a, _) = running();
    a.update(event(disclosed(
        2,
        Disclosure::NeedsSpecification { brief: 1 },
    )));
    let lines = system_lines(&a);
    assert!(lines.contains("worker 2/3"), "{lines}");
    assert!(lines.contains("brief 1 needs an answer"), "{lines}");
}

/// The system lines of the pane's transcript, one per line.
fn system_lines(a: &App) -> String {
    let lines: Vec<_> = chat_of(a)
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::System(line) => Some(line.as_str()),
            _ => None,
        })
        .collect();
    lines.join("\n")
}

// chat-pane / Notice is a system line, not history; agent-orchestrator /
// Silent worker outcomes are disclosed [W1]: each disclosure is a system line
// that names the worker id, kind and `engine>model`.
#[test]
fn worker_disclosures_are_system_lines_naming_the_worker() {
    let (mut a, _) = running();
    a.update(event(disclosed(1, Disclosure::EmptyLedger)));
    a.update(event(disclosed(
        2,
        Disclosure::StagedNotProposed { files: 2 },
    )));
    a.update(event(disclosed(
        3,
        Disclosure::StagedNotProposed { files: 1 },
    )));
    let all = system_lines(&a);
    let shown: Vec<_> = all.lines().filter(|l| l.starts_with("worker ")).collect();
    let shown = shown.join("\n");
    assert!(shown.is_ascii(), "{shown}");
    insta::assert_snapshot!("orch_worker_disclosures", shown);
}

fn degraded(why: Degrade) -> OrchestraEvent {
    OrchestraEvent::Degraded {
        run: RUN,
        worker: WorkerId(2),
        workers: 3,
        kind: Task::Review,
        engine: "ollama".into(),
        model: Some("qwen3".into()),
        why,
    }
}

// A worker that wrote its tool calls as text gets the cause and the remedy.
#[test]
fn a_tool_call_written_as_text_names_the_cause_and_the_remedy() {
    let (mut a, _) = running();
    a.update(event(disclosed(1, Disclosure::ToolCallAsText)));
    let shown = system_lines(&a);
    let line = shown.lines().find(|l| l.starts_with("worker ")).unwrap();
    assert!(line.is_ascii(), "{line}");
    assert!(
        line.ends_with(
            "ended done and changed no file; its reply holds tool calls written as text: the model may lack tool support"
        ),
        "{line}"
    );
}

// Guard: the plain empty-ledger notice does not claim the cause.
#[test]
fn guard_the_plain_empty_ledger_notice_does_not_name_a_cause() {
    let (mut a, _) = running();
    a.update(event(disclosed(1, Disclosure::EmptyLedger)));
    assert!(!system_lines(&a).contains("as text"));
}

fn refused(reason: &str) -> OrchestraEvent {
    OrchestraEvent::SpawnRefused {
        run: RUN,
        kind: Task::Code,
        reason: reason.into(),
    }
}

// Spec (Refused spawn is seen by the user, Turn degraded to no tools): the
// three notices are system lines, ASCII, each worker named `n/m kind
// engine>model`, a distinct reason per degrade.
#[test]
fn refusal_and_degraded_turn_notices_are_system_lines() {
    let (mut a, _) = running();
    a.update(event(refused("worker limit reached: max_workers is 2")));
    for why in [
        Degrade::NoTooling,
        Degrade::ToolsOff,
        Degrade::NoLocality,
        Degrade::NoHub,
    ] {
        a.update(event(degraded(why)));
    }
    let all = system_lines(&a);
    let shown: Vec<_> = all
        .lines()
        .filter(|l| l.starts_with("worker ") || l.starts_with("spawn "))
        .collect();
    let shown = shown.join("\n");
    assert!(shown.is_ascii(), "{shown}");
    insta::assert_snapshot!("orch_refusal_and_degraded_notices", shown);
}

// The notices are ASCII even when an engine or model name is not.
#[test]
fn notices_with_non_ascii_names_are_shown_in_ascii() {
    let (mut a, _) = running();
    a.update(event(refused("model caf\u{e9} is not downloaded")));
    a.update(event(OrchestraEvent::Degraded {
        run: RUN,
        worker: WorkerId(1),
        workers: 1,
        kind: Task::Review,
        engine: "ollama".into(),
        model: Some("qw\u{e9}n".into()),
        why: Degrade::NoHub,
    }));
    let all = system_lines(&a);
    let shown: Vec<_> = all
        .lines()
        .filter(|l| l.starts_with("worker ") || l.starts_with("spawn "))
        .collect();
    let shown = shown.join("\n");
    assert!(shown.is_ascii(), "{shown}");
    assert!(shown.contains("caf? is not downloaded"), "{shown}");
    assert!(shown.contains("qw?n"), "{shown}");
}

// chat-pane / Notice is a system line, not history, for the new notices too.
#[test]
fn refusal_and_degraded_notices_stay_out_of_the_next_orchestrator_turn() {
    let (mut a, turn) = running();
    a.update(event(refused("run paused")));
    a.update(event(degraded(Degrade::NoTooling)));
    a.update(delta(turn, "all done"));
    a.update(finish(turn));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert!(system_lines(&a).contains("run paused"), "still shown");
    let request = match ask(&mut a, "next").as_slice() {
        [.., Effect::OrchestrateSend { request, .. }] => request.clone(),
        other => panic!("an orchestrator turn: {other:?}"),
    };
    let sent: Vec<&str> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent, ["plan it", "all done", "next"]);
}

// chat-pane / Notice is a system line, not history: the next orchestrator
// turn carries the user's words and the coordinator's, not the notice.
#[test]
fn a_disclosure_stays_out_of_the_next_orchestrator_turn() {
    let (mut a, turn) = running();
    a.update(event(disclosed(1, Disclosure::EmptyLedger)));
    a.update(delta(turn, "all done"));
    a.update(finish(turn));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert!(system_lines(&a).contains("changed no file"), "still shown");
    let request = match ask(&mut a, "next").as_slice() {
        [.., Effect::OrchestrateSend { request, .. }] => request.clone(),
        other => panic!("an orchestrator turn: {other:?}"),
    };
    let sent: Vec<&str> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent, ["plan it", "all done", "next"]);
}

// chat-pane / Notice repeats: the same condition twice shows the line twice.
#[test]
fn a_disclosure_is_shown_each_time_it_happens() {
    let (mut a, _) = running();
    for _ in 0..2 {
        a.update(event(disclosed(1, Disclosure::EmptyLedger)));
    }
    let shown = system_lines(&a);
    assert_eq!(shown.matches("changed no file").count(), 2, "{shown}");
}

fn gated_off(a: &mut App) {
    a.ai.orchestrator.enabled = false;
}

// Review fix (4.1b): a continuation never starts on a pane that stopped
// orchestrating meanwhile: nothing is sent, the ledger is not pushed as a
// message, the run is cancelled and the transcript says so.
#[test]
fn a_continuation_on_a_pane_that_stopped_orchestrating_cancels_the_run() {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    gated_off(&mut a);
    let effects = a.update(finish(turn));
    assert!(attaches(&effects).is_none(), "{effects:?}");
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::ChatSend { .. })),
        "{effects:?}"
    );
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    let said = transcript(&a);
    assert!(said.contains("no longer orchestrating"), "{said}");
    assert!(!said.contains("LEDGER-TEXT"), "{said}");
    assert!(!said.contains("continuing"), "{said}");
}

// Review fix (4.1b): an orchestrator turn that failed is not continued, so a
// persistent provider error does not loop: the run stops and names the cause.
#[test]
fn a_failed_orchestrator_turn_stops_the_run_and_names_the_cause() {
    use crate::core::ai::chat::engine::ChatError;
    let fail = |turn| {
        AppEvent::Chat(
            chat_id(),
            turn,
            StreamEvent::Error(ChatError::Failed("401 unauthorized".into())),
        )
    };
    // The continuation arrives before the turn's end...
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    let effects = a.update(fail(turn));
    assert!(attaches(&effects).is_none(), "{effects:?}");
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    let said = transcript(&a);
    assert!(
        said.contains("run stopped: the orchestrator turn failed (401 unauthorized)"),
        "{said}"
    );
    // ... or after it.
    let (mut b, turn) = running();
    b.update(event(row(RUN, 1, WorkerStatus::Running)));
    b.update(fail(turn));
    let effects = b.update(event(OrchestraEvent::Continue(next_turn(2))));
    assert!(attaches(&effects).is_none(), "{effects:?}");
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(transcript(&b).contains("the orchestrator turn failed (401 unauthorized)"));
}

// A turn cut off (the stream ended with no final event, as at the turn cap)
// is the case the continuation exists for.
#[test]
fn an_interrupted_orchestrator_turn_is_continued() {
    use crate::core::ai::chat::engine::ChatError;
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    let cut = AppEvent::Chat(chat_id(), turn, StreamEvent::Error(ChatError::Interrupted));
    let effects = a.update(cut);
    assert!(attaches(&effects).is_some(), "{effects:?}");
}

// Review fix (4.1b): closing a pane takes its run, and the continuation it
// parked, with it.
#[test]
fn closing_the_pane_cancels_its_run() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(next_turn(2))));
    let effects = a.remove_pane(chat_id());
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
}

// Re-review check (4.1b): Esc or Ctrl+C during the orchestrator turn cancels
// the run first. A continuation that was parked, or that the manager sent just
// before the cancel reached it, never starts; the `Interrupted` a cancelled
// turn ends with is not a reason to continue.
#[test]
fn a_user_cancel_stops_every_continuation_of_the_run() {
    use crate::core::ai::chat::engine::ChatError;
    for key in [ctrl('c'), plain(KeyCode::Esc)] {
        // Parked before the cancel.
        let (mut a, turn) = running();
        a.update(event(row(RUN, 1, WorkerStatus::Running)));
        a.update(event(OrchestraEvent::Continue(next_turn(2))));
        let effects = a.update(key.clone());
        assert!(
            effects.contains(&Effect::ChatCancel(chat_id())),
            "{effects:?}"
        );
        let cut = AppEvent::Chat(chat_id(), turn, StreamEvent::Error(ChatError::Interrupted));
        assert!(attaches(&a.update(cut)).is_none());
        // Sent by the manager before it heard of the cancel.
        let (mut b, turn) = running();
        b.update(event(row(RUN, 1, WorkerStatus::Running)));
        b.update(key);
        let cut = AppEvent::Chat(chat_id(), turn, StreamEvent::Error(ChatError::Interrupted));
        b.update(cut);
        let late = b.update(event(OrchestraEvent::Continue(next_turn(2))));
        assert!(attaches(&late).is_none(), "{late:?}");
        b.update(event(OrchestraEvent::Ended { run: RUN }));
    }
}

// The class is shown when it says something; `other` adds nothing.
#[test]
fn the_alert_shows_a_class_that_says_something_and_omits_other() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Failed)));
    a.update(event(OrchestraEvent::Halted {
        run: RUN,
        worker: WorkerId(1),
        class: ErrorClass::Auth,
        text: "not logged in".into(),
    }));
    let text = a.chat_guidance(chat_id()).unwrap();
    assert!(text.contains("failed (auth): not logged in"), "{text}");
    a.update(event(halted(RUN, "boom")));
    let text = a.chat_guidance(chat_id()).unwrap();
    assert!(
        text.contains("failed: boom") && !text.contains("(other)"),
        "{text}"
    );
}

// Spec (agent-orchestrator, "Code worker refused with Write off"; chat-pane):
// the Write-off refusal reaches the pane as an ASCII system line that names
// the Write toggle and the menu step, and is not chat history.
#[test]
fn the_write_off_refusal_is_a_system_line_naming_the_toggle_and_the_step() {
    use crate::core::ai::orchestra::steps::WRITE_OFF;
    let (mut a, _) = running();
    let before = chat_of(&a).messages().count();
    a.update(event(refused(WRITE_OFF)));
    let all = system_lines(&a);
    let line = all
        .lines()
        .find(|l| l.starts_with("spawn of a code worker refused"))
        .expect("the refusal line");
    assert!(line.is_ascii(), "{line}");
    assert!(line.contains("Write") && line.contains("/write"), "{line}");
    assert_eq!(chat_of(&a).messages().count(), before);
}

// A retry or a relaunch carries the AI menu as it is at the answer, so the
// run does not decide with the menu it had at the spawn.
#[test]
fn the_answer_to_a_failure_carries_the_menu_as_it_is_now() {
    use crate::core::ai::{config::ToolToggle, tools::registry::Family};
    let ceiling = |effects: Vec<Effect>| match effects.as_slice() {
        [Effect::OrchDecide { ceiling, .. }] => *ceiling,
        other => panic!("one answer: {other:?}"),
    };
    let (mut a, _) = alerted();
    a.ai.set_toggle(ToolToggle::Write, false);
    let off = ceiling(a.update(key('r')));
    assert!(!off.contains(Family::Write));
    let (mut a, _) = alerted();
    a.ai.set_tools_enabled(true);
    a.ai.set_toggle(ToolToggle::Write, true);
    let on = ceiling(a.update(key('r')));
    assert!(on.contains(Family::Write));
}

// Decision 5 [W10b] / chat-pane Notice is a system line, not history: the
// shared-engine notice is one transcript line, in ASCII, and the next
// orchestrator turn carries only the user's words and the coordinator's.
#[test]
fn the_shared_engine_notice_is_a_system_line_out_of_the_next_turn() {
    let (mut a, turn) = running();
    let text = shared_engine_notice(WorkerId(1), WorkerId(2), "ollama");
    a.update(event(OrchestraEvent::Notice { text }));
    a.update(delta(turn, "all done"));
    a.update(finish(turn));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    let shown = system_lines(&a);
    assert!(shown.is_ascii(), "{shown}");
    insta::assert_snapshot!("orch_shared_engine_notice", shown);
    let request = match ask(&mut a, "next").as_slice() {
        [.., Effect::OrchestrateSend { request, .. }] => request.clone(),
        other => panic!("an orchestrator turn: {other:?}"),
    };
    let sent: Vec<&str> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent, ["plan it", "all done", "next"]);
}

// A notice of a run goes through `ascii()` like the other worker notices: an
// engine name that is not ASCII shows as `?`.
#[test]
fn a_run_notice_with_non_ascii_text_is_shown_in_ascii() {
    let (mut a, _) = running();
    let text = shared_engine_notice(WorkerId(1), WorkerId(2), "ollamä");
    a.update(event(OrchestraEvent::Notice { text }));
    let shown = system_lines(&a);
    assert!(shown.is_ascii(), "{shown}");
    assert!(shown.contains("share ollam?,"), "{shown}");
}

// The run-id diagnostic quotes an external error that may hold a non-ASCII
// path: it is shown as it is, not with `?` in place of the letters.
#[test]
fn the_run_id_diagnostic_keeps_a_non_ascii_path_intact() {
    let (mut a, _) = running();
    let text =
        "run ids could not be checked against stored runs: cannot read /home/jos\u{e9}/runs.db"
            .to_owned();
    a.update(event(OrchestraEvent::Notice { text: text.clone() }));
    let shown = system_lines(&a);
    assert!(shown.contains(&text), "{shown}");
}
