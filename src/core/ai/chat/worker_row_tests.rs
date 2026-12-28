//! The worker rows of an orchestrating chat (agent-orchestrator, Worker
//! result row): one row per worker, updated in place, never stored and
//! never sent as history.

use std::time::Duration;

use super::{
    engine::{Finish, Role},
    state_tests::{chat, ready},
    store::StoreCmd,
    *,
};
use crate::core::{
    ai::{
        chat::engine::Usage,
        config::Task,
        orchestra::{RunId, WorkerId, event::WorkerRow, worker::WorkerStatus},
    },
    layout::PaneId,
};

fn row(id: u32, status: WorkerStatus, elapsed: Option<u64>) -> WorkerRow {
    WorkerRow {
        run: RunId(7),
        id: WorkerId(id),
        kind: Task::Review,
        row: Task::Review,
        engine: "codex".into(),
        model: Some("gpt-5".into()),
        status,
        elapsed: elapsed.map(Duration::from_secs),
        usage: None,
        partial: false,
        overridden: false,
        inherited: false,
        clarifying: None,
        split: false,
    }
}

fn workers(state: &ChatState) -> Vec<&WorkerRow> {
    state
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::Worker(row) => Some(row),
            _ => None,
        })
        .collect()
}

fn texts(state: &ChatState) -> Vec<String> {
    state.lines(80).iter().map(|l| l.text.clone()).collect()
}

/// A chat that sent `q` and got `answer` back, the store told of it.
fn answered() -> ChatState {
    let mut state = chat();
    let turn = match state.send("q", &ready(), "sys") {
        SendOutcome::Sent { turn, .. } => turn,
        SendOutcome::Refused => panic!("send refused"),
    };
    state.apply(turn, StreamEvent::Delta("answer".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    state
}

// agent-orchestrator / Row follows the status: the same row shows each
// status with kind and `engine>model`.
#[test]
fn a_worker_row_follows_its_status_in_place() {
    let mut state = chat();
    for (status, shown) in [
        (WorkerStatus::Queued, "review codex>gpt-5 queued"),
        (WorkerStatus::Running, "review codex>gpt-5 running"),
    ] {
        state.worker_row(row(1, status, None));
        assert_eq!(workers(&state), [&row(1, status, None)]);
        assert!(
            texts(&state).iter().any(|t| t.ends_with(shown)),
            "{:?}",
            texts(&state)
        );
    }
    state.worker_row(row(2, WorkerStatus::Running, None));
    state.worker_row(row(1, WorkerStatus::Done, Some(12)));
    assert_eq!(
        workers(&state),
        [
            &row(1, WorkerStatus::Done, Some(12)),
            &row(2, WorkerStatus::Running, None)
        ],
        "one row per worker, in the order they came"
    );
    let lines = texts(&state);
    assert!(
        lines
            .iter()
            .any(|t| t.ends_with("review codex>gpt-5 done 12.0s n/a")),
        "{lines:?}"
    );
}

// agent-orchestrator / Not in history: a finished worker's row is neither a
// message nor sent with the next request.
#[test]
fn a_worker_row_is_not_sent_as_history() {
    let mut state = answered();
    state.worker_row(row(1, WorkerStatus::Done, Some(3)));
    assert_eq!(state.messages().count(), 2);
    let SendOutcome::Sent { request, .. } = state.send("next", &ready(), "sys") else {
        panic!("send refused");
    };
    let sent: Vec<(Role, &str)> = request
        .messages
        .iter()
        .map(|m| (m.role, m.content.as_str()))
        .collect();
    assert_eq!(
        sent,
        [
            (Role::User, "q"),
            (Role::Assistant, "answer"),
            (Role::User, "next")
        ]
    );
}

// agent-orchestrator / Not in history; chat-history saving unchanged: the
// store gets the same commands with or without worker rows.
#[test]
fn a_worker_row_never_reaches_the_store() {
    let pane = PaneId::FIRST;
    let mut plain = answered();
    let mut with_rows = answered();
    with_rows.worker_row(row(1, WorkerStatus::Running, None));
    with_rows.worker_row(row(1, WorkerStatus::Done, Some(3)));
    let saved = with_rows.store_cmds(pane, &[]);
    assert_eq!(saved, plain.store_cmds(pane, &[]));
    assert!(
        matches!(
            saved.as_slice(),
            [StoreCmd::Create { .. }, StoreCmd::Append { .. }]
        ),
        "{saved:?}"
    );
    assert!(!format!("{saved:?}").contains("codex"));
}

fn used(input: u64, output: u64, cost_micros: Option<u64>) -> Usage {
    Usage {
        input,
        output,
        cost_micros,
    }
}

fn with_usage(mut row: WorkerRow, usage: Usage) -> WorkerRow {
    row.usage = Some(usage);
    row
}

fn ends_with(state: &ChatState, tail: &str) -> bool {
    texts(state).iter().any(|t| t.ends_with(tail))
}

fn run_rows(state: &ChatState) -> Vec<&RunUsage> {
    state
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::RunUsage(row) => Some(row),
            _ => None,
        })
        .collect()
}

// agent-orchestrator / Usage summed: a worker that reported shows its
// numbers, one that did not shows `n/a`, and a running one shows neither.
#[test]
fn a_finished_worker_row_shows_its_usage_or_n_a() {
    let mut state = chat();
    state.worker_row(row(1, WorkerStatus::Running, None));
    assert!(ends_with(&state, "review codex>gpt-5 running"));
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(12)),
        used(12_345, 450, Some(4936)),
    ));
    assert!(
        ends_with(
            &state,
            "review codex>gpt-5 done 12.0s 12.3k in 450 out $0.0049"
        ),
        "{:?}",
        texts(&state)
    );
    state.worker_row(row(2, WorkerStatus::Done, Some(3)));
    assert!(
        ends_with(&state, "review codex>gpt-5 done 3.0s n/a"),
        "{:?}",
        texts(&state)
    );
}

#[test]
fn a_cost_the_engine_did_not_report_is_left_out_not_zero() {
    let mut state = chat();
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(1)),
        used(950, 1_500, None),
    ));
    assert!(
        ends_with(&state, "done 1.0s 950 in 1.5k out"),
        "{:?}",
        texts(&state)
    );
}

#[test]
fn the_run_row_shows_the_sum_and_skips_the_worker_without_usage() {
    let mut state = chat();
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(5)),
        used(1_000, 100, Some(1000)),
    ));
    state.worker_row(row(2, WorkerStatus::Done, Some(6)));
    state.worker_row(with_usage(
        row(3, WorkerStatus::Done, Some(7)),
        used(2_000, 200, Some(2000)),
    ));
    assert_eq!(
        run_rows(&state),
        [&RunUsage {
            run: RunId(7),
            usage: Some(used(3_000, 300, None)),
            partial: true
        }]
    );
    assert!(
        ends_with(&state, "run 3.0k in 300 out (partial)"),
        "{:?}",
        texts(&state)
    );
}

#[test]
fn the_run_row_is_n_a_when_no_worker_reported_and_waits_for_a_finished_one() {
    let mut state = chat();
    state.worker_row(row(1, WorkerStatus::Running, None));
    assert!(run_rows(&state).is_empty(), "nothing finished yet");
    state.worker_row(row(1, WorkerStatus::Done, Some(2)));
    assert_eq!(
        run_rows(&state),
        [&RunUsage {
            run: RunId(7),
            usage: None,
            partial: true
        }]
    );
    assert!(ends_with(&state, "run n/a"), "{:?}", texts(&state));
}

#[test]
fn a_run_row_stays_one_and_last_as_workers_update() {
    let mut state = chat();
    state.worker_row(row(1, WorkerStatus::Done, Some(2)));
    state.worker_row(row(2, WorkerStatus::Running, None));
    state.worker_row(row(2, WorkerStatus::Done, Some(3)));
    assert_eq!(run_rows(&state).len(), 1);
    assert!(matches!(state.entries().last(), Some(Entry::RunUsage(_))));
}

#[test]
fn a_cost_missing_from_one_worker_leaves_the_run_cost_unknown() {
    let mut state = chat();
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(5)),
        used(10, 1, Some(1000)),
    ));
    state.worker_row(with_usage(
        row(2, WorkerStatus::Done, Some(6)),
        used(10, 1, None),
    ));
    assert!(ends_with(&state, "run 20 in 2 out"), "{:?}", texts(&state));
}

#[test]
fn the_run_row_is_not_sent_as_history() {
    let mut state = answered();
    state.worker_row(row(1, WorkerStatus::Done, Some(3)));
    assert_eq!(state.messages().count(), 2);
}

#[test]
fn a_partial_worker_row_says_so() {
    let mut state = chat();
    let mut partial = with_usage(row(1, WorkerStatus::Done, Some(2)), used(100, 5, None));
    partial.partial = true;
    state.worker_row(partial);
    assert!(
        ends_with(&state, "done 2.0s 100 in 5 out (partial)"),
        "{:?}",
        texts(&state)
    );
}

#[test]
fn a_complete_run_row_has_no_marker_and_keeps_the_cost() {
    let mut state = chat();
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(5)),
        used(10, 1, Some(1000)),
    ));
    state.worker_row(with_usage(
        row(2, WorkerStatus::Done, Some(6)),
        used(10, 1, Some(2000)),
    ));
    assert!(
        ends_with(&state, "run 20 in 2 out $0.0030"),
        "{:?}",
        texts(&state)
    );
}

#[test]
fn the_run_row_is_partial_while_a_worker_runs_or_after_one_failed_with_nothing() {
    let mut state = chat();
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(5)),
        used(10, 1, Some(1000)),
    ));
    state.worker_row(row(2, WorkerStatus::Running, None));
    assert!(
        ends_with(&state, "run 10 in 1 out (partial)"),
        "{:?}",
        texts(&state)
    );
    state.worker_row(with_usage(
        row(2, WorkerStatus::Done, Some(6)),
        used(5, 1, Some(500)),
    ));
    assert!(
        ends_with(&state, "run 15 in 2 out $0.0015"),
        "{:?}",
        texts(&state)
    );
    state.worker_row(row(3, WorkerStatus::Failed, Some(1)));
    assert!(
        ends_with(&state, "run 15 in 2 out (partial)"),
        "{:?}",
        texts(&state)
    );
}

#[test]
fn a_refused_worker_never_ran_so_it_does_not_make_the_run_partial() {
    let mut state = chat();
    state.worker_row(with_usage(
        row(1, WorkerStatus::Done, Some(5)),
        used(10, 1, Some(1000)),
    ));
    state.worker_row(row(2, WorkerStatus::Refused, None));
    assert!(
        ends_with(&state, "run 10 in 1 out $0.0010"),
        "{:?}",
        texts(&state)
    );
}

// agent-orchestrator / Row shows the clarification (W8c, 20.3): a done worker
// that called `needs_specification` says so in its row; any other row does not.
#[test]
fn a_worker_row_says_it_needs_specification() {
    let mut asked = row(1, WorkerStatus::Done, Some(3));
    asked.clarifying = Some(1);
    let mut state = chat();
    state.worker_row(asked);
    state.worker_row(row(2, WorkerStatus::Done, Some(3)));
    let lines = texts(&state);
    let said = |l: &&String| l.contains("needs specification");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("done 3.0s") && l.contains("needs specification")),
        "{lines:?}"
    );
    assert_eq!(lines.iter().filter(said).count(), 1, "{lines:?}");
}

// Review fix: the third asker's row says the limit was reached, never `3 of 2`.
#[test]
fn the_third_askers_row_says_the_limit_was_reached() {
    let mut third = row(3, WorkerStatus::Done, Some(3));
    third.clarifying = Some(3);
    let mut state = chat();
    state.worker_row(third);
    let lines = texts(&state);
    let said = |l: &String| l.contains("needs specification, limit reached (2 rounds)");
    assert!(lines.iter().any(said), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("round 3")), "{lines:?}");
}

// Spec (chat-pane, "A limit and a clarification stop are visible", W9b 22.7):
// the row of a worker that ended with a split chosen says `split`, and no
// clarification round.
#[test]
fn a_split_row_says_split_and_no_round() {
    let mut split = row(2, WorkerStatus::Done, Some(3));
    split.split = true;
    let mut state = chat();
    state.worker_row(split);
    let lines = texts(&state);
    let said = |l: &String| l.contains(" split") && !l.contains("needs specification");
    assert!(lines.iter().any(said), "{lines:?}");
}

// Spec (chat-pane, "Row shows the round", W8c 20.3): the row of a worker that
// ended "needs specification" in round 2 says `round 2 of 2`.
#[test]
fn a_clarifying_row_shows_its_round() {
    let mut second = row(2, WorkerStatus::Done, Some(3));
    second.clarifying = Some(2);
    let mut state = chat();
    state.worker_row(second);
    let lines = texts(&state);
    let said = |l: &String| l.contains("needs specification, round 2 of 2");
    assert!(lines.iter().any(said), "{lines:?}");
}

// A worker on the engine of an unassigned task row says `(default)`, like the
// menu row; the run's override says `(override)` instead.
#[test]
fn a_worker_row_marks_a_default_engine_and_an_override() {
    let mut worker = row(1, WorkerStatus::Running, None);
    worker.inherited = true;
    assert_eq!(
        transcript::worker_line(&worker),
        "review codex>gpt-5 (default) running"
    );
    worker.overridden = true;
    assert_eq!(
        transcript::worker_line(&worker),
        "review codex>gpt-5 (override) running"
    );
}

// A worker of a role names it next to its kind.
#[test]
fn a_worker_of_a_role_names_it() {
    let mut state = chat();
    let mut lens = row(1, WorkerStatus::Queued, None);
    lens.row = Task::RiskLens;
    state.worker_row(lens);
    let shown = "review (risk-lens) codex>gpt-5 queued";
    assert!(texts(&state).iter().any(|t| t.ends_with(shown)));
}
