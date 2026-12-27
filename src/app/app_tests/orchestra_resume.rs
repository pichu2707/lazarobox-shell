//! Resuming an interrupted run (agent-orchestrator S9 9.1c; Run view and
//! persistence, "Restart shows an interrupted run"): `Ctrl+Space r r` starts a
//! new run seeded with the stored goal, `Ctrl+Space r d` discards it. Nothing
//! runs without that choice, the read scope is asked again by the new run, and
//! a run answered either way is not offered again.

use std::path::PathBuf;

use super::chat_live::{chat_id, chat_of, ctrl};
use super::orchestra_run::{RUN, event, row, running};
use super::orchestra_send::{orch_ai, orch_app_with, toggle};
use super::*;
use crate::core::ai::{
    chat::{Entry, store::StoreReply},
    orchestra::{
        RunId,
        record::{RunPhase, RunRecord, WorkerRecord},
        worker::WorkerStatus,
    },
};

fn stored(id: u64, goal: &str) -> RunRecord {
    elsewhere(id, goal, Some(HERE))
}

/// The folder the test chat opens in.
const HERE: &str = "/launch";

fn elsewhere(id: u64, goal: &str, folder: Option<&str>) -> RunRecord {
    RunRecord {
        id,
        goal: goal.to_owned(),
        phase: RunPhase::Interrupted,
        workers: vec![
            WorkerRecord {
                id: 1,
                kind: "review".into(),
                engine: "codex".into(),
                model: None,
                status: "running".into(),
            },
            WorkerRecord {
                id: 2,
                kind: "review".into(),
                engine: "codex".into(),
                model: None,
                status: "done".into(),
            },
        ],
        folder: folder.map(PathBuf::from),
        supersedes: None,
        trail: None,
    }
}

fn recovered(a: &mut App, runs: Vec<RunRecord>) {
    a.update(AppEvent::Store(StoreReply::RunsRecovered {
        pane: chat_id(),
        runs,
    }));
}

pub(super) fn keys(a: &mut App, keys: &str) -> Vec<Effect> {
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    press(a, keys)
}

fn system(a: &App) -> Vec<String> {
    (chat_of(a).entries().iter())
        .filter_map(|e| match e {
            Entry::System(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn closes(effects: &[Effect], run: u64) -> usize {
    (effects.iter())
        .filter(|e| {
            matches!(e, Effect::Store(StoreCmd::SaveRun { run: r, .. })
                if r.id == run && r.phase == RunPhase::Ended)
        })
        .count()
}

fn turn_of(effects: &[Effect]) -> Option<(&ChatRequest, &OrchSend)> {
    effects.iter().find_map(|e| match e {
        Effect::OrchestrateSend { request, orch, .. } => Some((request, &**orch)),
        _ => None,
    })
}

/// A ready pane in ORCH with run 9 found interrupted.
pub(super) fn interrupted_app() -> App {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    recovered(&mut a, vec![stored(9, "port the parser")]);
    a
}

#[test]
fn the_pane_names_how_to_resume_or_discard() {
    let a = interrupted_app();
    let said = system(&a);
    assert!(
        said.iter()
            .any(|l| l.contains("Ctrl+Space r r") && l.contains("Ctrl+Space r d")),
        "{said:?}"
    );
}

// Scenario: Restart shows an interrupted run. Nothing runs until the choice.
#[test]
fn nothing_runs_until_the_user_chooses() {
    let mut a = interrupted_app();
    let effects = a.update(event(row(RUN, 1, WorkerStatus::Done)));
    assert!(turn_of(&effects).is_none());
}

#[test]
fn resume_starts_a_new_run_seeded_with_the_goal_and_closes_the_old_row() {
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let (request, orch) = turn_of(&effects).expect("an orchestrator turn");
    let text = &request.messages.last().unwrap().content;
    assert!(
        text.contains("port the parser") && text.contains("run 9"),
        "{text}"
    );
    assert!(
        text.contains("worker 1") && !text.contains("worker 2"),
        "{text}"
    );
    assert!(text.contains("read scope"), "{text}");
    // A new run: no continuation of an old one.
    assert!(orch.attach.is_none());
    // The old row stays interrupted until the new run has a worker.
    assert_eq!(closes(&effects, 9), 0);
    // Not offered twice here while the new run starts.
    assert!(turn_of(&keys(&mut a, "rr")).is_none());
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

// The new run stores the old goal, not the seed message around it.
#[test]
fn the_resumed_run_keeps_the_original_goal() {
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    assert!(turn_of(&effects).is_some());
    let saved = a.update(event(row(RunId(900), 1, WorkerStatus::Running)));
    let goals: Vec<_> = saved
        .iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::SaveRun { run, .. }) => Some(run.goal.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(goals, ["port the parser"]);
    assert_eq!(effects_goal(&effects), Some("port the parser".to_owned()));
}

#[test]
fn resume_with_orch_off_says_how_to_turn_it_on_and_keeps_the_run() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    recovered(&mut a, vec![stored(9, "g")]);
    toggle(&mut a);
    let effects = keys(&mut a, "rr");
    assert!(turn_of(&effects).is_none() && closes(&effects, 9) == 0);
    assert!(
        a.notice().is_some_and(|n| n.contains("Ctrl+O")),
        "{:?}",
        a.notice()
    );
    toggle(&mut a);
    assert!(turn_of(&keys(&mut a, "rr")).is_some());
}

#[test]
fn resume_with_the_gate_off_says_so_and_changes_nothing() {
    let mut ai = orch_ai();
    ai.orchestrator.enabled = false;
    let mut a = orch_app_with(ai);
    let effects = keys(&mut a, "rr");
    assert!(effects.is_empty());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("orchestrator is off"))
    );
}

#[test]
fn resume_refuses_while_a_run_is_active_and_keeps_the_interrupted_one() {
    let (mut a, _) = running();
    recovered(&mut a, vec![stored(9, "g")]);
    let effects = keys(&mut a, "rr");
    assert!(turn_of(&effects).is_none() && closes(&effects, 9) == 0);
    assert!(
        a.notice().is_some_and(|n| n.contains("run")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn discard_closes_the_row_and_starts_nothing() {
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rd");
    assert!(turn_of(&effects).is_none());
    assert_eq!(closes(&effects, 9), 1);
    assert!(
        system(&a)
            .iter()
            .any(|l| l.contains("run 9") && l.contains("discarded"))
    );
    assert!(closes(&keys(&mut a, "rd"), 9) == 0);
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

#[test]
fn the_newest_interrupted_run_goes_first() {
    let mut a = interrupted_app();
    recovered(&mut a, vec![stored(12, "newer"), stored(9, "older")]);
    assert_eq!(closes(&keys(&mut a, "rd"), 12), 1);
    assert_eq!(closes(&keys(&mut a, "rd"), 9), 1);
}

#[test]
fn resume_never_wipes_a_draft_in_the_composer() {
    let mut a = interrupted_app();
    super::chat_live::type_text(&mut a, "half a thought");
    let effects = keys(&mut a, "rr");
    assert!(turn_of(&effects).is_none() && closes(&effects, 9) == 0);
    assert_eq!(chat_of(&a).composer().text(), "half a thought");
    assert!(a.notice().is_some_and(|n| n.contains("composer")));
}

fn effects_goal(effects: &[Effect]) -> Option<String> {
    turn_of(effects).map(|(_, orch)| orch.goal.clone())
}

fn saved_runs(effects: &[Effect]) -> Vec<RunRecord> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::SaveRun { run, .. }) => Some((**run).clone()),
            _ => None,
        })
        .collect()
}

// 9.1c review W1: a run is resumed or discarded only in the folder it started
// in. A goal from another folder never leaves in this pane's turn.
#[test]
fn a_run_of_another_folder_is_refused_and_its_goal_never_sent() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    recovered(
        &mut a,
        vec![elsewhere(9, "secret plan", Some("/secret-proj"))],
    );
    for key in ["rr", "rd"] {
        let effects = keys(&mut a, key);
        assert!(effects.is_empty(), "{key}: {effects:?}");
        assert!(
            a.notice().is_some_and(|n| n.contains("other folder")),
            "{:?}",
            a.notice()
        );
        assert!(!format!("{effects:?}").contains("secret plan"));
    }
}

// A run stored before folders were kept has no folder: it is treated as
// another folder and never resumed from a pane that has one.
#[test]
fn a_run_with_no_stored_folder_is_not_resumable() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    recovered(&mut a, vec![elsewhere(9, "old goal", None)]);
    let effects = keys(&mut a, "rr");
    assert!(effects.is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("other folder")));
}

// The start-up notice counts the runs of other folders without their goal.
#[test]
fn the_notice_counts_other_folders_runs_and_never_shows_their_goal() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    recovered(
        &mut a,
        vec![
            elsewhere(12, "secret plan", Some("/secret-proj")),
            stored(11, "mine"),
            elsewhere(9, "old secret", None),
        ],
    );
    let said = system(&a);
    let all = said.join("\n");
    assert!(!all.contains("secret"), "{said:?}");
    assert!(all.contains("run 11") && all.contains("mine"), "{said:?}");
    assert!(
        said.iter()
            .any(|l| l.contains("2 runs interrupted in other folders")),
        "{said:?}"
    );
    // Only the run of this folder is acted on.
    assert_eq!(closes(&keys(&mut a, "rd"), 11), 1);
    let discarded = keys(&mut a, "rd");
    assert!(discarded.is_empty(), "{discarded:?}");
}

// 9.1c review W2: the old row closes with the new run's first worker, in the
// same save, naming the run it supersedes and the folder the run started in.
#[test]
fn the_first_worker_of_the_resumed_run_closes_the_old_row() {
    let mut a = interrupted_app();
    keys(&mut a, "rr");
    let saved = saved_runs(&a.update(event(row(RunId(900), 1, WorkerStatus::Running))));
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].supersedes, Some(9));
    assert_eq!(saved[0].folder.as_deref(), Some(std::path::Path::new(HERE)));
    // Later saves of that run do not name it again.
    let more = saved_runs(&a.update(event(row(RunId(900), 2, WorkerStatus::Running))));
    assert_eq!(more[0].supersedes, None);
}

fn still_offered(a: &mut App) {
    let said = system(a);
    assert!(
        said.iter()
            .any(|l| l.contains("run 9 is still interrupted") && l.contains("Ctrl+Space r r")),
        "{said:?}"
    );
    let again = keys(a, "rr");
    assert!(turn_of(&again).is_some(), "offered again");
}

#[test]
fn a_resume_turn_that_fails_before_any_worker_leaves_the_run_offered() {
    use crate::core::ai::chat::engine::{ChatError, StreamEvent};
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = match effects.iter().find_map(|e| match e {
        Effect::OrchestrateSend { turn, .. } => Some(*turn),
        _ => None,
    }) {
        Some(turn) => turn,
        None => panic!("no turn"),
    };
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Error(ChatError::Failed("could not start".into())),
    ));
    still_offered(&mut a);
}

#[test]
fn a_resume_turn_cancelled_before_any_worker_leaves_the_run_offered() {
    let mut a = interrupted_app();
    keys(&mut a, "rr");
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    a.update(ctrl('c'));
    still_offered(&mut a);
}

/// The resume turn of the interrupted app, ended normally with no worker.
fn resumed_and_waiting() -> App {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    a
}

// D6: the coordinator waits for the user's reply: the pane says the run waits
// (not that it is "still interrupted"), and `r r` does not resume it twice.
#[test]
fn a_resume_turn_that_ends_with_no_worker_waits_for_the_reply() {
    let mut a = resumed_and_waiting();
    let said = system(&a);
    assert!(
        said.iter().any(|l| l.contains("run 9 waits for your reply")
            && l.contains("closes when a worker starts")),
        "{said:?}"
    );
    assert!(
        said.iter()
            .all(|l| !l.contains("run 9 is still interrupted")),
        "{said:?}"
    );
    let again = keys(&mut a, "rr");
    assert!(turn_of(&again).is_none(), "not resumed twice");
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("waits for your reply")),
        "{:?}",
        a.notice()
    );
}

// D6: toggling ORCH in the pane gives the run back to the list, said.
#[test]
fn toggling_orch_while_the_run_waits_offers_it_again() {
    let mut a = resumed_and_waiting();
    toggle(&mut a);
    let said = system(&a);
    assert!(
        said.iter()
            .any(|l| l.contains("run 9 is still interrupted") && l.contains("Ctrl+Space r r")),
        "{said:?}"
    );
    toggle(&mut a);
    let again = keys(&mut a, "rr");
    assert!(turn_of(&again).is_some(), "offered again");
}

// D6: a reply that starts no worker gives the run back; one that starts a
// worker closes it.
#[test]
fn a_reply_that_starts_no_worker_offers_the_run_again() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = resumed_and_waiting();
    let reply = super::chat_live::ask(&mut a, "what is left?");
    let turn = reply
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("the reply is a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let said = system(&a);
    assert!(
        said.iter()
            .any(|l| l.contains("run 9 is still interrupted")),
        "{said:?}"
    );
}

// D6: the run a pane waits on is not offered to a second pane of the same
// folder.
#[test]
fn a_second_pane_is_not_offered_the_run_another_pane_waits_on() {
    let mut a = resumed_and_waiting();
    keys(&mut a, "c");
    assert_eq!(a.focused(), super::chat_history::second_chat());
    let again = keys(&mut a, "rr");
    assert!(turn_of(&again).is_none());
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

// Re-review W2: the stream's `Done` and the run manager's worker rows travel
// on separate channels, so the first worker can arrive after the turn ended.
// The run is then put back, and that worker still closes it and withdraws it.
#[test]
fn a_worker_arriving_after_the_turns_done_still_closes_the_old_run() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let saved = saved_runs(&a.update(event(row(RunId(900), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, Some(9));
    // Closed in the store and no longer offered here.
    assert!(turn_of(&keys(&mut a, "rr")).is_none());
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

// The link does not outlive the next turn: after a resume turn that failed, a
// later, unrelated run of the pane never closes an interrupted run.
#[test]
fn a_later_fresh_run_does_not_close_a_run_whose_resume_was_abandoned() {
    use crate::core::ai::chat::engine::{ChatError, StreamEvent};
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Error(ChatError::Failed("could not start".into())),
    ));
    super::chat_live::ask(&mut a, "something else");
    let saved = saved_runs(&a.update(event(row(RunId(901), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, None);
    // Still on the list: the refusal is the active run, not an empty list.
    keys(&mut a, "rr");
    assert_ne!(a.notice(), Some("No interrupted run to resume or discard"));
}

// D6: the resume turn ends with the coordinator waiting for the user; the
// user's reply starts the run that relaunches the worker, and that run closes
// the interrupted one, so a restart does not name it again.
#[test]
fn the_run_the_users_reply_starts_closes_the_resumed_run() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    super::chat_live::ask(&mut a, "ok, relaunch");
    let saved = saved_runs(&a.update(event(row(RunId(901), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, Some(9));
    // Closed in the store and no longer offered here.
    assert!(turn_of(&keys(&mut a, "rr")).is_none());
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

// D6: the link lasts for the reply only; a second unrelated turn after it
// closes nothing.
#[test]
fn the_link_to_the_resumed_run_lasts_for_the_reply_only() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let reply = super::chat_live::ask(&mut a, "what is left?");
    let turn = reply
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("the reply is a turn");
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    // The reply started no worker; the next turn is a different question.
    super::chat_live::ask(&mut a, "something else");
    let saved = saved_runs(&a.update(event(row(RunId(902), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, None);
}

/// The orchestrator turn among `effects`.
fn turn_id(effects: &[Effect]) -> u64 {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn")
}

// D6: a worker that arrives after the reply turn's Done (the rows travel apart
// from the stream) still closes the resumed run.
#[test]
fn a_worker_arriving_after_the_replys_done_still_closes_the_resumed_run() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = resumed_and_waiting();
    let turn = turn_id(&super::chat_live::ask(&mut a, "ok, relaunch"));
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let saved = saved_runs(&a.update(event(row(RunId(901), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, Some(9));
    assert!(turn_of(&keys(&mut a, "rr")).is_none());
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

// D6: a reply that errors keeps the wait; the retried reply closes the run.
#[test]
fn a_reply_that_errors_and_is_retried_still_closes_the_resumed_run() {
    use crate::core::ai::chat::engine::{ChatError, StreamEvent};
    let mut a = resumed_and_waiting();
    let turn = turn_id(&super::chat_live::ask(&mut a, "ok, relaunch"));
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Error(ChatError::Failed("engine down".into())),
    ));
    // Still waiting, not offered twice.
    assert!(turn_of(&keys(&mut a, "rr")).is_none());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("waits for your reply"))
    );
    super::chat_live::ask(&mut a, "ok, relaunch, again");
    let saved = saved_runs(&a.update(event(row(RunId(902), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, Some(9));
}

// D6: a reply whose run has a live worker closes the resumed run at the
// worker, and the end of that turn does not offer it again.
#[test]
fn the_end_of_a_reply_turn_with_a_live_run_does_not_reoffer_a_closed_run() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    let mut a = resumed_and_waiting();
    let turn = turn_id(&super::chat_live::ask(&mut a, "ok, relaunch"));
    let saved = saved_runs(&a.update(event(row(RunId(901), 1, WorkerStatus::Running))));
    assert_eq!(saved[0].supersedes, Some(9));
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let said = system(&a);
    assert!(
        said.iter()
            .all(|l| !l.contains("run 9 is still interrupted")),
        "{said:?}"
    );
}

fn recovers(effects: &[Effect]) -> usize {
    (effects.iter())
        .filter(|e| matches!(e, Effect::Store(StoreCmd::RecoverRuns { .. })))
        .count()
}

/// A ready chat whose ORCH was never turned on in this process.
fn never_orch_app() -> App {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    orch_app_with(ai)
}

// #501: the answer does not depend on whether ORCH was ever on. The store has
// not been asked yet, so `r r` asks it and says so instead of "none"; the
// answer completes the key that waited for it.
#[test]
fn resume_with_orch_never_on_asks_the_store_and_the_reply_completes_the_key() {
    let mut a = never_orch_app();
    let effects = keys(&mut a, "rr");
    assert_eq!(recovers(&effects), 1);
    let notice = a.notice().expect("a notice, never silence");
    assert!(notice.contains("Looking for interrupted runs"), "{notice}");
    assert!(!notice.contains("again"), "{notice}");
    recovered(&mut a, vec![stored(9, "port the parser")]);
    assert_eq!(
        a.notice(),
        Some("Turn ORCH on in this pane first (Ctrl+O), then resume the run")
    );
    let again = keys(&mut a, "rr");
    assert_eq!(recovers(&again), 0, "asked once per process");
    assert_eq!(
        a.notice(),
        Some("Turn ORCH on in this pane first (Ctrl+O), then resume the run")
    );
}

// A second press before the reply asks nothing more and never says "none".
#[test]
fn a_double_press_before_the_reply_repeats_the_looking_notice() {
    let mut a = never_orch_app();
    assert_eq!(recovers(&keys(&mut a, "rr")), 1);
    assert_eq!(recovers(&keys(&mut a, "rr")), 0);
    let notice = a.notice().expect("a notice");
    assert!(notice.contains("Looking for interrupted runs"), "{notice}");
}

// The last key pressed while waiting is the one the reply completes.
#[test]
fn the_reply_completes_a_pending_discard() {
    let mut a = interrupted_app_on_demand();
    keys(&mut a, "rr");
    keys(&mut a, "rd");
    let effects = a.update(AppEvent::Store(StoreReply::RunsRecovered {
        pane: chat_id(),
        runs: vec![stored(9, "port the parser")],
    }));
    assert_eq!(closes(&effects, 9), 1, "{effects:?}");
}

/// ORCH on, found interrupted runs only after the key is pressed: the store
/// was asked by the key, not by the toggle.
fn interrupted_app_on_demand() -> App {
    never_orch_app()
}

// The reply while ORCH is on completes the resume itself.
#[test]
fn the_reply_completes_a_pending_resume_with_orch_on() {
    let mut a = never_orch_app();
    // Turning ORCH on asks the store; do not answer, press the key instead.
    toggle(&mut a);
    assert_eq!(recovers(&keys(&mut a, "rr")), 0);
    let effects = a.update(AppEvent::Store(StoreReply::RunsRecovered {
        pane: chat_id(),
        runs: vec![stored(9, "port the parser")],
    }));
    assert!(turn_of(&effects).is_some(), "{effects:?}");
}

fn runs_failed() -> AppEvent {
    AppEvent::Store(StoreReply::RunsFailed {
        pane: chat_id(),
        saving: false,
    })
}

// A failed read is never read as "none": every first press says it, the next
// one retries.
#[test]
fn after_a_failed_read_a_press_says_so_and_the_next_one_retries() {
    let mut a = never_orch_app();
    keys(&mut a, "rr");
    a.update(runs_failed());
    assert_eq!(a.notice(), Some("could not read the stored runs"));
    // The failure was the answer to that press: the next one retries.
    let retry = keys(&mut a, "rr");
    assert_eq!(recovers(&retry), 1);
    assert!(a.notice().is_some_and(|n| n.contains("Looking")));
    // A second failure, after the pane line was said once, still shows.
    a.update(runs_failed());
    assert_eq!(a.notice(), Some("could not read the stored runs"));
}

#[test]
fn a_failed_read_with_no_key_waiting_shows_the_notice_on_the_next_press() {
    let mut a = never_orch_app();
    toggle(&mut a);
    a.update(runs_failed());
    keys(&mut a, "rr");
    assert_eq!(a.notice(), Some("could not read the stored runs"));
    assert_eq!(recovers(&keys(&mut a, "rr")), 1, "the next press retries");
}

// A store that never answers is a failed read after ten seconds.
#[test]
fn a_store_that_never_answers_ends_as_a_failed_read() {
    let mut a = never_orch_app();
    keys(&mut a, "rr");
    NOW_MS.with(|n| n.set(n.get() + 11_000));
    keys(&mut a, "rr");
    assert_eq!(a.notice(), Some("interrupted runs could not be read"));
    assert_ne!(a.notice(), Some("No interrupted run to resume or discard"));
}

// The pane that asked closed before the reply: nothing breaks, the list is
// known afterwards.
#[test]
fn a_reply_after_the_pane_closed_is_harmless() {
    let mut a = never_orch_app();
    keys(&mut a, "rr");
    let mut ids = crate::core::layout::PaneIds::default();
    let gone = (0..50).map(|_| ids.alloc()).last().unwrap();
    let effects = a.update(AppEvent::Store(StoreReply::RunsRecovered {
        pane: gone,
        runs: vec![stored(9, "port the parser")],
    }));
    assert!(effects.is_empty());
    assert!(a.notice().is_none_or(|n| !n.contains("Looking")));
}

// The Looking notice does not outlive the answer.
#[test]
fn the_looking_notice_is_replaced_when_the_reply_arrives() {
    let mut a = never_orch_app();
    keys(&mut a, "rr");
    recovered(&mut a, Vec::new());
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

#[test]
fn discard_with_orch_never_on_asks_the_store_and_says_so() {
    let mut a = never_orch_app();
    let effects = keys(&mut a, "rd");
    assert_eq!(recovers(&effects), 1);
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("Looking for interrupted runs"))
    );
}

// Nothing interrupted: once the store answered, the old message stands.
#[test]
fn resume_with_nothing_interrupted_still_says_none_after_the_answer() {
    let mut a = never_orch_app();
    keys(&mut a, "rr");
    recovered(&mut a, Vec::new());
    keys(&mut a, "rr");
    assert_eq!(a.notice(), Some("No interrupted run to resume or discard"));
}

// #501 regression (manual test of 1.2.1): the key's answer must reach the
// screen. A notice that is set but not redrawn leaves the group hint of the
// key up and the user with no feedback.
mod feedback_is_drawn {
    use super::*;

    /// The status bar as drawn now: it must show `needle` and no stale hint.
    fn shows(a: &mut App, needle: &str) {
        assert!(a.take_dirty(), "a frame is due: {needle}");
        assert_eq!(a.input(), InputMode::Terminal, "the key group is over");
        let bar = a.status_path(120);
        assert!(bar.contains(needle), "{bar:?}");
        assert!(
            !bar.contains("resume interrupted run"),
            "stale hint: {bar:?}"
        );
    }

    fn quiet(a: &mut App) {
        a.take_dirty();
    }

    #[test]
    fn never_on_looking_then_the_answer_are_drawn() {
        for key in ["rr", "rd"] {
            let mut a = never_orch_app();
            quiet(&mut a);
            keys(&mut a, key);
            shows(&mut a, "Looking for interrupted runs");
            recovered(&mut a, Vec::new());
            shows(&mut a, "No interrupted run to resume or discard");
        }
    }

    #[test]
    fn orch_on_and_known_empty_says_none_and_draws_it() {
        for key in ["rr", "rd"] {
            let mut a = never_orch_app();
            toggle(&mut a);
            recovered(&mut a, Vec::new());
            quiet(&mut a);
            keys(&mut a, key);
            shows(&mut a, "No interrupted run to resume or discard");
        }
    }

    #[test]
    fn orch_on_with_the_reply_still_to_come_is_drawn() {
        let mut a = never_orch_app();
        toggle(&mut a);
        quiet(&mut a);
        keys(&mut a, "rr");
        shows(&mut a, "Looking for interrupted runs");
        recovered(&mut a, Vec::new());
        shows(&mut a, "No interrupted run to resume or discard");
    }
}

// Spec (An undelegated coordinator reply is disclosed): a resume turn that
// ends with no worker leaves the coordinator waiting for the user, and the pane
// already says so; the undelegated notice is dropped there, in either order.
#[test]
fn a_resume_waiting_for_a_reply_gets_no_undelegated_notice() {
    let undelegated =
        || event(crate::core::ai::orchestra::event::OrchestraEvent::Undelegated { run: RUN });
    let notices = |a: &App| {
        system(a)
            .iter()
            .filter(|l| l.starts_with("Enter delegate"))
            .count()
    };

    let mut a = resumed_and_waiting();
    a.update(undelegated());
    assert_eq!(notices(&a), 0, "the event after the wait began");

    let mut a = interrupted_app();
    let effects = keys(&mut a, "rr");
    let turn = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .expect("a turn");
    a.update(undelegated());
    a.update(AppEvent::Chat(
        chat_id(),
        turn,
        crate::core::ai::chat::engine::StreamEvent::Done(
            crate::core::ai::chat::engine::Finish::Stop,
        ),
    ));
    assert_eq!(notices(&a), 0, "the event before the turn's end");
    assert!(
        system(&a)
            .iter()
            .any(|l| l.contains("waits for your reply")),
        "{:?}",
        system(&a)
    );
}

// Display only: the stored trail reaches neither the resume turn nor the
// continuation that follows; the stop report, which is for the owner, shows it.
#[test]
fn the_stored_trail_never_reaches_a_model_request() {
    use crate::core::ai::chat::engine::{Finish, StreamEvent};
    use crate::core::ai::orchestra::event::{Continuation, OrchestraEvent};
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let mut old = stored(9, "port the parser");
    old.trail = Some(
        "cut 0\nexec curl TRAILMARK -> error: exit 101\nworker 1: exec curl WORKMARK -> error"
            .into(),
    );
    recovered(&mut a, vec![old]);

    let effects = keys(&mut a, "rr");
    let (request, orch) = turn_of(&effects).expect("the resume turn");
    assert!(
        request
            .messages
            .last()
            .is_some_and(|m| m.content.contains("port the parser"))
    );
    assert!(!format!("{request:?}").contains("TRAILMARK"));
    assert!(!format!("{orch:?}").contains("TRAILMARK"));
    assert!(!format!("{request:?}").contains("WORKMARK"));
    assert!(!format!("{orch:?}").contains("WORKMARK"));
    let turn = turn_id(&effects);

    a.update(event(row(RunId(900), 1, WorkerStatus::Running)));
    a.update(event(OrchestraEvent::Continue(Continuation {
        run: RunId(900),
        turn: 2,
        max: 6,
        text: "LEDGER-TEXT".to_owned(),
    })));
    let next = a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let (request, orch) = turn_of(&next).expect("the continuation turn");
    let last = request.messages.last().map(|m| m.content.as_str());
    assert_eq!(last, Some("LEDGER-TEXT"));
    assert!(!format!("{request:?}").contains("TRAILMARK"));
    assert!(!format!("{orch:?}").contains("TRAILMARK"));
    assert!(!format!("{request:?}").contains("WORKMARK"));
    assert!(!format!("{orch:?}").contains("WORKMARK"));

    a.update(event(OrchestraEvent::Stopped {
        run: RunId(900),
        reason: "run stopped: it took max_turns (6) orchestrator turns".to_owned(),
    }));
    assert!(system(&a).iter().any(|l| l.contains("TRAILMARK")));
    assert!(system(&a).iter().any(|l| l.contains("WORKMARK")));
}

// local-only-mode, Cloud engines are refused for every task: the resume goes
// through the same send, so a cloud coordinator sends nothing and the run
// stays offered.
#[test]
fn local_only_refuses_the_resume_on_a_cloud_coordinator_and_keeps_the_run() {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    ai.set_local_only(true);
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    recovered(&mut a, vec![stored(9, "port the parser")]);
    let effects = keys(&mut a, "rr");
    assert!(turn_of(&effects).is_none() && closes(&effects, 9) == 0);
    assert_eq!(
        a.chat_guidance(chat_id()).as_deref(),
        Some(
            "claude: cloud engine, not used while local only is on: \
             pick a local engine in the menu (Ctrl+Space m)"
        )
    );
}
