//! The close of a run that applied a change (acceptance-judges S4, J13, J15;
//! spec: Tests evidence before the run closes, A run ends by itself).

use super::*;
use crate::core::ai::orchestra::commands::{Ran, RanEnd};

const NO_TESTS: &str = "no tests ran \u{b7} Enter to finish anyway \u{b7} Esc to keep working";

fn applied(lab: &Lab, run: RunId, paths: &[&str]) {
    let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
    (lab.manager.on_run(pane(), run, |live| {
        live.run.applied(WorkerId(1), &paths);
    }))
    .expect("the run is live");
}

fn tested(lab: &Lab, run: RunId, facts: &str) {
    let ran = Ran {
        program: "cargo".to_owned(),
        command: "cargo test".to_owned(),
        end: RanEnd::Ended {
            facts: facts.to_owned(),
            tail: String::new(),
        },
    };
    (lab.manager.on_run(pane(), run, |live| {
        live.run.ran(WorkerId(1), ran);
    }))
    .expect("the run is live");
}

fn waits(events: &[OrchestraEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            OrchestraEvent::CloseWait { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn ended(events: &[OrchestraEvent], run: RunId) -> usize {
    let is_end = |event: &&OrchestraEvent| **event == OrchestraEvent::Ended { run };
    events.iter().filter(is_end).count()
}

// An applied change with no test holds the run: it says why, once per turn
// end, and does not end.
#[tokio::test]
async fn an_applied_change_with_no_test_waits_for_the_user_instead_of_ending() {
    let mut lab = lab(Script::Hang);
    let (run, _handle) = lab.start_read(codex_both());
    applied(&lab, run, &["src/a.rs"]);
    lab.sent();
    lab.manager.turn_ended(pane(), run);
    let events = lab.sent();
    assert_eq!(waits(&events), vec![NO_TESTS.to_owned()], "{events:?}");
    assert_eq!(ended(&events, run), 0, "{events:?}");
    // Esc kept it open: the next close checks again.
    lab.manager.turn_ended(pane(), run);
    assert_eq!(waits(&lab.sent()).len(), 1);
}

#[tokio::test]
async fn a_failed_test_waits_with_its_command_and_exit() {
    let mut lab = lab(Script::Hang);
    let (run, _handle) = lab.start_read(codex_both());
    applied(&lab, run, &["src/a.rs"]);
    tested(&lab, run, "exit code 1 after 2.0s");
    lab.sent();
    lab.manager.turn_ended(pane(), run);
    let line = "tests failed \u{b7} cargo test \u{b7} exit 1 \u{b7} Enter to finish anyway \u{b7} Esc to keep working";
    assert_eq!(waits(&lab.sent()), vec![line.to_owned()]);
}

// Passing tests, a docs-only change and a run that applied nothing end by
// themselves, with no prompt; the first two say their line once.
#[tokio::test]
async fn a_passing_docs_only_or_unchanged_run_ends_by_itself() {
    let mut lab = lab(Script::Hang);
    let notes = |events: &[OrchestraEvent]| -> Vec<String> {
        events
            .iter()
            .filter_map(|event| match event {
                OrchestraEvent::Notice { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    for (paths, facts, note) in [
        (
            &["src/a.rs"][..],
            Some("exit code 0 after 1.0s"),
            Some("tests: cargo test passed"),
        ),
        (
            &["README.md", "docs/a.md"][..],
            None,
            Some("tests: no tests needed (docs only)"),
        ),
        (&[][..], None, None),
    ] {
        let (run, _handle) = lab.start_read(codex_both());
        applied(&lab, run, paths);
        if let Some(facts) = facts {
            tested(&lab, run, facts);
        }
        lab.sent();
        lab.manager.turn_ended(pane(), run);
        let events = lab.sent();
        assert!(waits(&events).is_empty(), "{events:?}");
        assert_eq!(ended(&events, run), 1, "{events:?}");
        assert_eq!(
            notes(&events),
            note.map(str::to_owned).into_iter().collect::<Vec<_>>()
        );
    }
}

// The orchestrator's `finish` is refused while the gap stands, and says the
// run waits for the user, not for a retry.
#[tokio::test]
async fn a_finish_with_the_gap_standing_is_refused_and_keeps_the_run_open() {
    let mut lab = lab(Script::Hang);
    let (run, handle) = lab.start_read(codex_both());
    applied(&lab, run, &["src/a.rs"]);
    lab.sent();
    let refused = handle
        .call(OrchCall::Finish {
            summary: "all done".to_owned(),
        })
        .await;
    assert!(
        refused.is_error && refused.text.contains(NO_TESTS),
        "{refused:?}"
    );
    lab.manager.turn_ended(pane(), run);
    let events = lab.sent();
    assert_eq!(waits(&events), vec![NO_TESTS.to_owned()]);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, OrchestraEvent::Closed { .. }))
    );
}

// Enter: the run finishes with the orchestrator's summary and the user's
// choice in the close report, and ends once.
#[tokio::test]
async fn enter_finishes_the_held_run_once_and_records_the_choice() {
    let mut lab = lab(Script::Hang);
    let (run, handle) = lab.start_read(codex_both());
    applied(&lab, run, &["src/a.rs"]);
    let _ = handle
        .call(OrchCall::Finish {
            summary: "all done".to_owned(),
        })
        .await;
    lab.manager.turn_ended(pane(), run);
    lab.sent();
    lab.manager.close(pane(), run);
    let events = lab.sent();
    let closed: Vec<&String> = events
        .iter()
        .filter_map(|event| match event {
            OrchestraEvent::Closed { summary, .. } => Some(summary),
            _ => None,
        })
        .collect();
    let [summary] = closed.as_slice() else {
        panic!("one close: {events:?}");
    };
    assert!(summary.contains("all done"), "{summary}");
    assert!(
        summary.contains("tests: none ran, finished by the user"),
        "{summary}"
    );
    assert_eq!(ended(&events, run), 1, "{events:?}");
    // A second Enter finds no run: it is said, nothing ends twice.
    lab.manager.close(pane(), run);
    let again = lab.sent();
    assert_eq!(ended(&again, run), 0, "{again:?}");
    assert!(
        again.contains(&OrchestraEvent::Dropped { run }),
        "{again:?}"
    );
}

// Enter on a hold the orchestrator never finished (its turn just ended).
#[tokio::test]
async fn enter_on_a_run_with_no_finish_call_closes_it_with_a_fixed_summary() {
    let mut lab = lab(Script::Hang);
    let (run, _handle) = lab.start_read(codex_both());
    applied(&lab, run, &["src/a.rs"]);
    tested(&lab, run, "exit code 2 after 1.0s");
    lab.manager.turn_ended(pane(), run);
    lab.sent();
    lab.manager.close(pane(), run);
    let events = lab.sent();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, OrchestraEvent::Closed { summary, .. }
            if summary.contains("tests: failed, finished by the user"))),
        "{events:?}"
    );
    assert_eq!(ended(&events, run), 1, "{events:?}");
}
