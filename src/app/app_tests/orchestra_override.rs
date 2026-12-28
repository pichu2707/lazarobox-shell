//! The run-scoped override of a failure alert (agent-orchestrator, Failure
//! options and relaunch; config-menu, Picker opened from a failure notice):
//! `m` and `p` open the detached picker, a choice relaunches the worker and
//! reaches later rosters, and nothing is ever saved. Also the visible answer
//! to a retry the run manager could not apply. State asserts only.

use super::chat_live::{
    ask, chat_id, chat_of, code, composer, ctrl, finish, plain, repeat, type_text,
};
use super::orchestra_run::{RUN, alert, alerted, event, halted};
use super::*;
use crate::core::ai::{
    chat::engine::{Availability, OrchSend},
    orchestra::{
        RunId, WorkerId,
        event::{OrchestraEvent, WorkerRow},
        run::UserChoice,
        worker::{ErrorClass, WorkerStatus},
    },
};

/// What the run's overrides give `task`, on an empty menu.
fn picked(a: &App, task: Task) -> crate::core::ai::config::Assignment {
    let over = chat_of(a).orch_overrides().expect("an override");
    over.apply(&AiConfig::default()).get(task).clone()
}

/// Whether the transcript says exactly `line`.
fn said(a: &App, line: &str) -> bool {
    let system = |e: &crate::core::ai::chat::Entry| matches!(e, crate::core::ai::chat::Entry::System(l) if l == line);
    chat_of(a).entries().iter().any(system)
}

fn guidance(a: &App) -> String {
    a.chat_guidance(chat_id()).unwrap_or_default()
}

/// Moves the picker's cursor down until `[label]` is under it.
fn to(a: &mut App, label: &str) {
    for _ in 0..16 {
        if guidance(a).contains(&format!("[{label}]")) {
            return;
        }
        a.update(key('j'));
    }
    panic!("no `[{label}]` in {}", guidance(a));
}

/// The roster the effects carry, either the relaunch's or the next turn's.
fn relaunch_roster(effects: &[Effect]) -> crate::core::ai::orchestra::run::Roster {
    match effects {
        [
            Effect::OrchDecide {
                choice: UserChoice::Relaunch(roster),
                ..
            },
        ] => roster.clone(),
        other => panic!("one relaunch: {other:?}"),
    }
}

fn next_turn_roster(a: &mut App, turn: u64) -> crate::core::ai::orchestra::run::Roster {
    a.update(finish(turn));
    match ask(a, "next").as_slice() {
        [.., Effect::OrchestrateSend { orch, .. }] => {
            let OrchSend { roster, .. } = orch.as_ref();
            roster.clone()
        }
        other => panic!("an orchestrator turn: {other:?}"),
    }
}

fn claude_ready(roster: &crate::core::ai::orchestra::run::Roster, task: Task) -> bool {
    matches!(roster.get(task), Availability::Ready { engine, .. } if engine == "claude")
}

/// The failed worker is a `review` on codex; the menu has no `review`.
/// `p`, then claude, then its first model.
fn override_review_to_claude(a: &mut App) -> Vec<Effect> {
    a.update(key('p'));
    to(a, "claude");
    a.update(plain(KeyCode::Enter));
    // The same key again within the hold window would be a held key.
    let_go();
    a.update(plain(KeyCode::Enter))
}

// config-menu / Change model opens level 2; modal-input / Change keys.
#[test]
fn m_opens_the_models_of_the_engine_in_use_and_hides_the_alert_keys() {
    let (mut a, _) = alerted();
    assert_eq!(a.update(key('m')), vec![]);
    let text = guidance(&a);
    assert!(text.starts_with("Model for review (codex)"), "{text}");
    assert!(
        text.contains("[gpt-5]"),
        "the cursor is on the model in use"
    );
    assert_eq!(composer(&a), "", "the key was not typed");
}

// config-menu / Change provider opens level 1.
#[test]
fn p_opens_the_engines() {
    let (mut a, _) = alerted();
    assert_eq!(a.update(key('p')), vec![]);
    let text = guidance(&a);
    assert!(text.starts_with("Engine for review"), "{text}");
    assert!(text.contains("[codex]"), "{text}");
}

// modal-input / Change keys: `m`, Esc, `p` opens the model picker, returns
// the alert, then opens the engine picker; config-menu / Esc creates no
// override.
#[test]
fn esc_returns_to_the_alert_without_an_override() {
    let (mut a, _) = alerted();
    let before = a.ai().clone();
    a.update(key('m'));
    assert_eq!(a.update(plain(KeyCode::Esc)), vec![], "nothing relaunches");
    assert!(guidance(&a).starts_with("run paused:"), "{}", guidance(&a));
    assert!(alert(&a).is_some());
    assert!(chat_of(&a).orch_overrides().is_none());
    a.update(key('p'));
    assert!(guidance(&a).starts_with("Engine for review"));
    assert_eq!(a.update(plain(KeyCode::Esc)), vec![]);
    assert_eq!(a.ai(), &before);
}

// modal-input / Failure alert keys: the letters act only with an empty
// composer.
#[test]
fn m_and_p_are_typed_into_a_message() {
    let (mut a, _) = alerted();
    type_text(&mut a, "a");
    a.update(key('m'));
    a.update(key('p'));
    assert_eq!(composer(&a), "amp");
    assert!(guidance(&a).starts_with("run paused:"));
}

// While the picker is open the run stays paused: its keys are the picker's,
// and the alert's `r` and `c` do not answer it.
#[test]
fn the_picker_takes_the_keys_while_it_is_open() {
    let (mut a, _) = alerted();
    a.update(key('m'));
    for ignored in [key('r'), key('c'), key('x')] {
        assert_eq!(a.update(ignored), vec![]);
    }
    assert!(guidance(&a).starts_with("Model for review"));
    assert_eq!(composer(&a), "");
    assert!(alert(&a).is_some(), "the run is still paused");
}

// Ctrl+C cancels the turn and the run through the picker too.
#[test]
fn ctrl_c_still_cancels_with_the_picker_open() {
    let (mut a, _) = alerted();
    a.update(key('p'));
    let effects = a.update(ctrl('c'));
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
}

// agent-orchestrator / Change provider relaunches on the new one; config-menu
// / Choice is an override, not a save; config-persistence / A failure picker
// choice is never persisted.
#[test]
fn a_choice_relaunches_the_worker_on_the_override_and_saves_nothing() {
    let (mut a, _) = alerted();
    let before = a.ai().clone();
    let effects = override_review_to_claude(&mut a);
    assert!(claude_ready(&relaunch_roster(&effects), Task::Review));
    assert_eq!(alert(&a), None, "answered");
    assert_eq!(a.ai(), &before, "the menu configuration is untouched");
    assert!(!guidance(&a).contains("Model for"), "the picker is closed");
    assert_eq!(picked(&a, Task::Review).engine.as_deref(), Some("claude"));
}

// agent-orchestrator / Override ends with the run: a new orchestrator turn
// replaces the run, so it starts from the menu values even before the old
// run's `Ended` arrives (review C2).
#[test]
fn a_new_turn_before_ended_starts_from_the_menu_values() {
    let (mut a, turn) = alerted();
    override_review_to_claude(&mut a);
    let roster = next_turn_roster(&mut a, turn);
    assert_eq!(roster.get(Task::Review), &Availability::Unassigned);
    // The old run lives until the new one speaks (its start can fail).
    assert!(chat_of(&a).orch_overrides().is_some());
    a.update(event(OrchestraEvent::Worker(WorkerRow {
        run: RunId(8),
        ..worker_of(kind_row(1, Task::Review, "claude", None))
    })));
    assert!(chat_of(&a).orch_overrides().is_none());
}

fn worker_of(event: OrchestraEvent) -> WorkerRow {
    match event {
        OrchestraEvent::Worker(row) => row,
        other => panic!("a worker row: {other:?}"),
    }
}

/// A worker row of `kind` on `engine`.
fn kind_row(id: u32, kind: Task, engine: &str, model: Option<&str>) -> OrchestraEvent {
    OrchestraEvent::Worker(WorkerRow {
        run: RUN,
        id: WorkerId(id),
        kind,
        row: kind,
        engine: engine.into(),
        model: model.map(str::to_owned),
        status: WorkerStatus::Failed,
        elapsed: None,
        usage: None,
        partial: false,
        overridden: false,
        inherited: false,
        clarifying: None,
        split: false,
    })
}

// Inside one run a second pick keeps the first: the relaunch roster carries
// both overrides.
#[test]
fn a_second_pick_in_the_run_keeps_the_first() {
    let (mut a, _) = alerted();
    override_review_to_claude(&mut a);
    a.update(event(kind_row(2, Task::Code, "codex", Some("gpt-5"))));
    a.update(event(OrchestraEvent::Halted {
        run: RUN,
        worker: WorkerId(2),
        class: ErrorClass::Conflict,
        text: "boom".into(),
    }));
    let_go();
    a.update(key('p'));
    to(&mut a, "claude");
    a.update(plain(KeyCode::Enter));
    let_go();
    let roster = relaunch_roster(&a.update(plain(KeyCode::Enter)));
    assert!(claude_ready(&roster, Task::Review), "the first pick stays");
    assert!(claude_ready(&roster, Task::Code), "and the second applies");
}

// agent-orchestrator / Override ends with the run: the next run starts from
// the menu values.
#[test]
fn the_override_ends_with_the_run() {
    let (mut a, turn) = alerted();
    override_review_to_claude(&mut a);
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert!(chat_of(&a).orch_overrides().is_none());
    let roster = next_turn_roster(&mut a, turn);
    assert_eq!(roster.get(Task::Review), &Availability::Unassigned);
}

// An `Ended` of another run leaves the override of the current one.
#[test]
fn the_end_of_another_run_keeps_the_override() {
    let (mut a, _) = alerted();
    override_review_to_claude(&mut a);
    a.update(event(OrchestraEvent::Ended { run: RunId(3) }));
    assert!(chat_of(&a).orch_overrides().is_some());
}

// agent-orchestrator / Override shown: the rows of the affected workers carry
// the marker, an earlier row does not.
#[test]
fn the_override_is_marked_on_later_rows() {
    let (mut a, _) = alerted();
    override_review_to_claude(&mut a);
    let pick = picked(&a, Task::Review);
    a.update(event(kind_row(
        2,
        Task::Review,
        pick.engine.as_deref().expect("an engine"),
        pick.model.as_deref(),
    )));
    let marked: Vec<bool> = chat_of(&a)
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            crate::core::ai::chat::Entry::Worker(row) => Some(row.overridden),
            _ => None,
        })
        .collect();
    assert_eq!(marked, [false, true], "worker 1 ran before the override");
}

// Review C1: a picker left open is cleared by Ctrl+C at once, and the guidance
// shows nothing of it before or after `Ended`.
#[test]
fn ctrl_c_closes_an_open_picker_and_ended_leaves_the_guidance_clean() {
    let (mut a, _) = alerted();
    a.update(key('p'));
    a.update(ctrl('c'));
    assert!(chat_of(&a).orch_picker().is_none());
    assert_eq!(
        a.chat_guidance(chat_id()),
        Some(crate::app::orchestra::HINT_RUN.to_owned()),
        "no picker without an alert"
    );
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert!(chat_of(&a).orch_picker().is_none());
    // The run was a request through the orchestrator: the stop hint is spent.
    assert_eq!(a.chat_guidance(chat_id()), None);
}

#[test]
fn ended_closes_an_open_picker() {
    let (mut a, _) = alerted();
    a.update(key('m'));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    assert!(chat_of(&a).orch_picker().is_none());
    assert_eq!(
        a.chat_guidance(chat_id()),
        Some(crate::app::orchestra::HINT_RUN.to_owned())
    );
}

// The picker is shown only while its alert exists.
#[test]
fn the_picker_is_not_shown_without_its_alert() {
    let (mut a, _) = alerted();
    a.update(key('m'));
    a.panes
        .get_mut(&chat_id())
        .and_then(PaneState::chat_mut)
        .expect("a chat")
        .set_orch_alert(None);
    assert_eq!(
        a.chat_guidance(chat_id()),
        Some(crate::app::orchestra::HINT_RUN.to_owned())
    );
}

// Review W1: only a row on the override's engine carries the marker; a worker
// already running on the old engine does not, whenever its update arrives.
#[test]
fn a_row_still_on_the_old_engine_is_not_marked() {
    let (mut a, _) = alerted();
    a.update(event(kind_row(2, Task::Review, "codex", Some("gpt-5"))));
    override_review_to_claude(&mut a);
    let pick = picked(&a, Task::Review);
    a.update(event(kind_row(2, Task::Review, "codex", Some("gpt-5"))));
    a.update(event(kind_row(
        1,
        Task::Review,
        pick.engine.as_deref().expect("an engine"),
        pick.model.as_deref(),
    )));
    let marks: Vec<(u32, bool)> = chat_of(&a)
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            crate::core::ai::chat::Entry::Worker(row) => Some((row.id.0, row.overridden)),
            _ => None,
        })
        .collect();
    assert_eq!(marks, [(1, true), (2, false)]);
}

// Review W3: what the picker says is a line of the transcript, so it neither
// relabels the alert as `try again` nor erases a retry-failed note.
#[test]
fn a_picker_line_does_not_relabel_the_alert_or_erase_a_failed_retry() {
    let (mut a, _) = super::orchestra_run::running();
    a.update(event(OrchestraEvent::Halted {
        run: RUN,
        worker: WorkerId(9),
        class: ErrorClass::Conflict,
        text: "boom".into(),
    }));
    a.update(key('m'));
    assert!(said(&a, "cannot change: that worker is not shown any more"));
    let text = guidance(&a);
    assert!(text.contains("r retry"), "not relabeled: {text}");
    a.update(key('r'));
    a.update(event(OrchestraEvent::Declined {
        run: RUN,
        worker: WorkerId(9),
        class: ErrorClass::Conflict,
        text: "boom".into(),
        reason: "could not seal the previous error".into(),
    }));
    let_go();
    a.update(key('m'));
    let text = guidance(&a);
    assert!(text.contains("retry failed: could not seal"), "{text}");
    assert!(text.contains("r try again"), "{text}");
}

// Review W4: the picker says what Esc does.
#[test]
fn the_picker_says_esc_cancels() {
    let (mut a, _) = alerted();
    a.update(key('p'));
    let text = guidance(&a);
    assert!(text.ends_with("Esc cancel"), "{text}");
}

// Review W5 (user decision): a choice that cannot run is refused at pick time.
#[test]
fn an_unavailable_choice_is_refused_at_pick_time() {
    let (mut a, _) = alerted();
    let before = a.ai().clone();
    a.update(key('p'));
    to(&mut a, "(default \u{b7} use general)");
    assert_eq!(a.update(plain(KeyCode::Enter)), vec![], "no relaunch");
    assert!(chat_of(&a).orch_overrides().is_none(), "no override");
    assert!(alert(&a).is_some(), "the user stays in the alert");
    assert_eq!(a.ai(), &before);
    assert!(guidance(&a).starts_with("run paused:"), "{}", guidance(&a));
    assert!(said(&a, "engine not available"));
    let_go();
    assert_eq!(
        a.update(key('r')),
        vec![super::orchestra_run::decide(UserChoice::Retry)]
    );
}

// Review W6: while the picker is open every key but Ctrl+C is swallowed, the
// shifted ones too: nothing reaches the hidden composer.
#[test]
fn the_open_picker_swallows_every_key_but_ctrl_c() {
    let (mut a, _) = alerted();
    a.update(key('p'));
    for stray in [
        code(KeyCode::Char('X'), KeyModifiers::SHIFT),
        code(KeyCode::Tab, KeyModifiers::NONE),
        code(KeyCode::Char('a'), KeyModifiers::ALT),
        code(KeyCode::Char('u'), KeyModifiers::CONTROL),
    ] {
        assert_eq!(a.update(stray), vec![]);
    }
    assert_eq!(composer(&a), "");
    assert!(chat_of(&a).orch_picker().is_some());
}

// Review S2: a held `m` (auto-repeat) opens nothing and types nothing.
#[test]
fn a_repeated_m_does_nothing() {
    let (mut a, _) = alerted();
    assert_eq!(
        a.update(repeat(KeyCode::Char('m'), KeyModifiers::NONE)),
        vec![]
    );
    assert!(chat_of(&a).orch_picker().is_none());
    assert_eq!(composer(&a), "");
}

fn dropped() -> AppEvent {
    event(OrchestraEvent::Dropped { run: RUN })
}

// Review fix 2 (C2 edge): a new turn whose run may never start leaves the old
// run's overrides alone; the new run still starts from the menu values, and
// the overrides go once the new run speaks.
#[test]
fn a_new_turn_keeps_the_old_overrides_until_its_own_run_speaks() {
    let (mut a, turn) = alerted();
    override_review_to_claude(&mut a);
    a.update(event(kind_row(2, Task::Code, "codex", Some("gpt-5"))));
    a.update(event(OrchestraEvent::Halted {
        run: RUN,
        worker: WorkerId(2),
        class: ErrorClass::Conflict,
        text: "boom".into(),
    }));
    let roster = next_turn_roster(&mut a, turn);
    assert_eq!(roster.get(Task::Review), &Availability::Unassigned);
    assert!(
        chat_of(&a).orch_overrides().is_some(),
        "the old run is live"
    );
    // The new turn failed to start: the old run's relaunch keeps the pick.
    let_go();
    a.update(key('p'));
    to(&mut a, "claude");
    a.update(plain(KeyCode::Enter));
    let_go();
    let roster = relaunch_roster(&a.update(plain(KeyCode::Enter)));
    assert!(claude_ready(&roster, Task::Review), "the first pick stays");
    // The new run speaks: the old overrides are gone.
    a.update(event(OrchestraEvent::Worker(WorkerRow {
        run: RunId(8),
        ..worker_of(kind_row(1, Task::Review, "codex", None))
    })));
    assert!(chat_of(&a).orch_overrides().is_none());
}

// Review fix 2: a pick the run manager dropped leaves no phantom override;
// one it acknowledged stays.
#[test]
fn a_dropped_pick_leaves_no_override_and_an_acknowledged_one_stays() {
    let (mut a, _) = alerted();
    override_review_to_claude(&mut a);
    a.update(dropped());
    assert!(chat_of(&a).orch_overrides().is_none(), "phantom removed");
    // Acknowledged by the relaunched worker's row, then a second pick dropped.
    let (mut a, _) = alerted();
    override_review_to_claude(&mut a);
    a.update(event(kind_row(1, Task::Review, "claude", None)));
    a.update(event(halted(RUN, "boom")));
    let_go();
    a.update(key('p'));
    to(&mut a, "claude");
    a.update(plain(KeyCode::Enter));
    let_go();
    a.update(plain(KeyCode::Enter));
    a.update(dropped());
    assert!(chat_of(&a).orch_overrides().is_some(), "the first stays");
    // An old dropped answer touches nothing.
    a.update(dropped());
    assert!(chat_of(&a).orch_overrides().is_some());
}

// Review W5 gap: an engine the detection does not offer (codex is not
// installed here) cannot be picked: no effect, no override, and the user is
// told why.
#[test]
fn an_engine_that_is_not_installed_cannot_be_picked() {
    let (mut a, _) = alerted();
    a.update(key('p'));
    to(&mut a, "codex");
    a.update(plain(KeyCode::Enter));
    let_go();
    assert_eq!(a.update(plain(KeyCode::Enter)), vec![], "no relaunch");
    assert!(chat_of(&a).orch_overrides().is_none());
    assert!(alert(&a).is_some(), "the user stays in the alert");
    assert!(
        said(&a, "engine not available"),
        "{:?}",
        chat_of(&a).entries()
    );
}

// Review fix 2: an engine-only pick that is the menu's own engine is no
// override, so its rows carry no marker.
#[test]
fn an_engine_only_pick_equal_to_the_menu_engine_is_not_marked() {
    let (mut a, _) = alerted();
    a.ai.set(
        Task::Review,
        crate::core::ai::config::Assignment {
            engine: Some("codex".into()),
            model: None,
        },
    );
    let chat = a
        .panes
        .get_mut(&chat_id())
        .and_then(PaneState::chat_mut)
        .expect("a chat");
    chat.override_task(
        RUN,
        Task::Review,
        crate::core::ai::config::Assignment {
            engine: Some("codex".into()),
            model: None,
        },
    );
    a.update(event(kind_row(2, Task::Review, "codex", Some("gpt-5"))));
    let marks: Vec<bool> = chat_of(&a)
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            crate::core::ai::chat::Entry::Worker(row) => Some(row.overridden),
            _ => None,
        })
        .collect();
    assert_eq!(marks, [false, false]);
}

// Review fix 2: the alert footer wraps on a narrow pane, none of it is cut.
#[test]
fn the_alert_footer_wraps_on_a_narrow_pane() {
    let (mut a, _) = alerted();
    a.update(AppEvent::Resize { cols: 40, rows: 25 });
    let shown = super::orchestra_toggle::screen_at(&a, 40, 25).replace('\u{2502}', " ");
    let words: std::collections::HashSet<&str> = shown.split_whitespace().collect();
    for word in guidance(&a).split_whitespace() {
        assert!(words.contains(word), "`{word}` cut off:\n{shown}");
    }
}

/// A run whose worker 1 was refused before it had an engine (`review` routed
/// to a model that is not downloaded), on a menu where `review` is `assigned`.
fn refused_unresolved(assigned: Option<(&str, &str)>) -> App {
    let mut ai = super::orchestra_send::orch_ai();
    ai.orchestrator.acknowledged = true;
    if let Some((engine, model)) = assigned {
        ai.set(
            Task::Review,
            crate::core::ai::config::Assignment {
                engine: Some(engine.into()),
                model: Some(model.into()),
            },
        );
    }
    let mut a = super::orchestra_send::orch_app_with(ai);
    super::orchestra_send::toggle(&mut a);
    ask(&mut a, "plan it");
    let mut refused = super::orchestra_run::row(RUN, 1, WorkerStatus::Refused);
    if let OrchestraEvent::Worker(row) = &mut refused {
        row.engine = String::new();
        row.model = None;
    }
    a.update(event(refused));
    a.update(event(OrchestraEvent::Halted {
        run: RUN,
        worker: WorkerId(1),
        class: ErrorClass::Setup,
        text: "ollama: llama3:8b is not downloaded: download required".into(),
    }));
    a
}

// #502: a refused worker has no engine, but `m` still opens the models of the
// engine its class is configured with, as the hint promises.
#[test]
fn m_on_a_refused_worker_opens_the_models_of_its_configured_engine() {
    let mut a = refused_unresolved(Some(("ollama", "llama3:8b")));
    assert_eq!(a.update(key('m')), vec![]);
    let text = guidance(&a);
    assert!(text.starts_with("Model for review (ollama)"), "{text}");
    // The worker never ran on that model: none is marked as in use.
    assert!(!text.contains('\u{25cf}'), "{text}");
}

// With nothing to take the engine from, the engine picker opens and the
// notice says why: never a silent change of what the key does.
#[test]
fn m_on_a_refused_worker_with_no_engine_anywhere_says_why_it_opens_the_engines() {
    let mut a = refused_unresolved(None);
    a.update(key('m'));
    let text = guidance(&a);
    assert!(text.starts_with("Engine for review"), "{text}");
    let notice = a.notice().expect("a notice");
    assert!(notice.contains("no engine"), "{notice}");
}

// #502: the alert of a refusal carries its class like any other failure.
#[test]
fn the_alert_of_a_refused_worker_shows_its_setup_class() {
    let a = refused_unresolved(Some(("ollama", "llama3:8b")));
    let text = guidance(&a);
    assert!(
        text.starts_with(
            "run paused: worker review no engine refused (setup): ollama: llama3:8b is not downloaded"
        ),
        "{text}"
    );
}

// Owner decision 2026-12-08: the failure picker choosing a llamacpp model that
// names one local GGUF adopts it before the worker is relaunched.
#[test]
fn a_choice_of_an_adoptable_llamacpp_model_saves_and_starts_it_before_the_relaunch() {
    use crate::core::ai::config::Assignment;
    let (mut a, _) = alerted();
    super::managed_start::with_stopped_llamacpp(&mut a, Task::Summarize, "zzz", &["/m/q.gguf"]);
    let picked = Assignment {
        engine: Some("llamacpp".into()),
        model: Some("q".into()),
    };
    let effects = a.choose_override(chat_id(), Task::Review, picked);
    super::managed_start::assert_adopts_before(&effects, |e| {
        matches!(e, Effect::OrchDecide { .. })
    });
    let notice = a.notice().expect("a notice");
    assert!(
        notice.ends_with("; saved as the llama.cpp model"),
        "{notice}"
    );
    let Some(Effect::OrchDecide {
        choice: UserChoice::Relaunch(roster),
        ..
    }) = effects.last()
    else {
        panic!("{effects:?}");
    };
    assert!(matches!(
        roster.get(Task::Review),
        Availability::Ready { engine, .. } if engine == "llamacpp"
    ));
}
