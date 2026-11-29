//! The tests evidence at the close of a run (acceptance-judges S4, J13, J15;
//! spec: Tests evidence before the run closes, A run ends by itself).

use std::time::{Duration, Instant};

use super::commands::{Ran, RanEnd};
use super::evidence::CLOSE_KEYS;
use super::ledger::{FinishError, Judgement, Verdict};
use super::run::{NextTurn, Roster, Run};
use super::steps::{Grant, Mark, Size, Step};
use super::{RunId, WorkerId};
use crate::core::ai::chat::engine::Availability;
use crate::core::ai::config::Task;

fn run() -> Run {
    let ready = Availability::Ready {
        engine: "claude".to_owned(),
        model: Some("opus".to_owned()),
    };
    let roster = Roster::new(vec![
        (Task::Orchestrate, ready.clone()),
        (Task::Code, ready.clone()),
        (Task::General, ready),
    ]);
    Run::new(RunId(3), roster, Duration::from_secs(600))
}

/// A run granted `implement` whose one `code` worker ended with a handoff.
fn written() -> (Run, WorkerId) {
    let mut run = run();
    for (step, mark) in [
        (Step::Authorize, Mark::Grant(Grant::Implement)),
        (Step::Explore, Mark::None),
        (Step::Resolve, Mark::None),
        (Step::Classify, Mark::Size(Size::Small)),
    ] {
        let note = Judgement {
            verdict: Verdict::OnCourse,
            reason: "fits".to_owned(),
            done: "x".to_owned(),
            left: String::new(),
            decisions: String::new(),
        };
        run.handoff_step(step, mark, note).expect("closed");
    }
    let now = Instant::now();
    let id = run.spawn(now, Task::Code, "p").expect("spawned");
    run.cancel(now, id);
    run.fallbacks();
    (run, id)
}

fn command(text: &str, facts: &str) -> Ran {
    Ran {
        program: text.split(' ').next().unwrap_or("").to_owned(),
        command: text.to_owned(),
        end: RanEnd::Ended {
            facts: facts.to_owned(),
            tail: String::new(),
        },
    }
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

fn held(run: &mut Run, line: &str) {
    let line = format!("{line} \u{b7} {CLOSE_KEYS}");
    assert_eq!(run.finish("done"), Err(FinishError::Evidence(line.clone())));
    assert_eq!(run.next_turn(), NextTurn::Hold);
    assert_eq!(run.hold_line(), Some(line));
}

#[test]
fn an_applied_change_with_no_test_holds_the_close_and_keeps_the_summary() {
    let (mut run, id) = written();
    run.applied(id, &paths(&["src/a.rs"]));
    held(&mut run, "no tests ran");
    assert_eq!(run.confirm_close().as_deref(), Some("done"));
    assert_eq!(
        run.tests_note().as_deref(),
        Some("tests: none ran, finished by the user")
    );
    assert!(run.finish("done").is_ok());
}

// The choice covers the batches applied so far: a new apply holds again, and a
// close that failed leaves the run unconfirmed.
#[test]
fn a_new_apply_after_enter_holds_the_close_again() {
    let (mut run, id) = written();
    run.applied(id, &paths(&["src/a.rs"]));
    held(&mut run, "no tests ran");
    run.confirm_close();
    assert_eq!(run.hold_line(), None);
    run.applied(id, &paths(&["src/b.rs"]));
    held(&mut run, "no tests ran");
    assert_eq!(run.tests_note(), None);
}

#[test]
fn a_close_that_failed_is_not_a_confirmed_one() {
    let (mut run, id) = written();
    run.applied(id, &paths(&["src/a.rs"]));
    held(&mut run, "no tests ran");
    run.confirm_close();
    run.unconfirm_close();
    held(&mut run, "no tests ran");
}

#[test]
fn a_hold_spends_no_turn_and_the_check_runs_again() {
    let (mut run, id) = written();
    run.applied(id, &paths(&["src/a.rs"]));
    let turns = run.turns();
    assert_eq!(run.next_turn(), NextTurn::Hold);
    assert_eq!(run.next_turn(), NextTurn::Hold);
    assert_eq!(run.turns(), turns);
    // A test that passes after the held close lifts it.
    run.ran(id, command("cargo test", "exit code 0 after 1.0s"));
    assert_eq!(run.next_turn(), NextTurn::Settle);
}

#[test]
fn a_test_after_the_apply_that_passed_lets_the_run_close_and_says_so() {
    let (mut run, id) = written();
    run.applied(id, &paths(&["src/a.rs"]));
    run.ran(id, command("cargo test --locked", "exit code 0 after 2.1s"));
    assert_eq!(run.next_turn(), NextTurn::Settle);
    assert!(run.finish("done").is_ok());
    assert_eq!(
        run.tests_note().as_deref(),
        Some("tests: cargo test --locked passed")
    );
}

#[test]
fn a_test_before_the_apply_and_a_command_that_is_no_test_do_not_count() {
    let (mut run, id) = written();
    run.ran(id, command("cargo test", "exit code 0 after 1.0s"));
    run.applied(id, &paths(&["src/a.rs"]));
    run.ran(id, command("cargo build", "exit code 0 after 1.0s"));
    held(&mut run, "no tests ran");
}

#[test]
fn a_failed_test_holds_with_its_command_and_exit() {
    let (mut run, id) = written();
    run.applied(id, &paths(&["src/a.rs"]));
    run.ran(id, command("cargo test", "exit code 1 after 3.0s"));
    held(&mut run, "tests failed \u{b7} cargo test \u{b7} exit 1");
    run.confirm_close();
    assert_eq!(
        run.tests_note().as_deref(),
        Some("tests: failed, finished by the user")
    );
}

#[test]
fn a_docs_only_change_is_not_held_and_one_code_file_lifts_the_exemption() {
    let (mut docs, id) = written();
    docs.applied(id, &paths(&["README.md", "docs/guide.md"]));
    assert_eq!(docs.next_turn(), NextTurn::Settle);
    assert!(docs.finish("done").is_ok());
    assert_eq!(
        docs.tests_note().as_deref(),
        Some("tests: no tests needed (docs only)")
    );

    let (mut mixed, id) = written();
    mixed.applied(id, &paths(&["README.md"]));
    mixed.applied(id, &paths(&["src/a.rs"]));
    held(&mut mixed, "no tests ran");
}

#[test]
fn a_run_with_nothing_applied_is_never_held() {
    let (mut run, id) = written();
    run.ran(id, command("cargo test", "exit code 1 after 1.0s"));
    assert_eq!(run.next_turn(), NextTurn::Settle);
    assert!(run.finish("done").is_ok());
    assert_eq!(run.tests_note(), None);
    assert_eq!(run.hold_line(), None);
}
