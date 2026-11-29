use serde_json::{Value, json};

use super::adapters::ToolExchange;
use super::step_check::{Missing, Step, Why, check as check_offered};

fn exchange(name: &str, arguments: Value, result: &str) -> ToolExchange {
    ToolExchange {
        name: name.into(),
        id: None,
        index: None,
        arguments,
        result: result.into(),
    }
}

fn wrote() -> ToolExchange {
    exchange("write_file", json!({"path": "fib.py"}), "staged fib.py")
}

fn pytest() -> ToolExchange {
    exchange(
        "run_command",
        json!({"program": "pytest", "args": []}),
        "exit code 0 after 0.4s\n2 passed",
    )
}

fn committed() -> ToolExchange {
    exchange("git_commit", json!({"message": "add"}), "committed abc123")
}

const ALL: [&str; 5] = [
    "write_file",
    "edit_file",
    "propose_batch",
    "run_command",
    "git_commit",
];

fn check<'a>(
    request: &str,
    answer: &str,
    exchanges: impl IntoIterator<Item = &'a ToolExchange>,
) -> Option<Missing> {
    let offered: Vec<String> = ALL.iter().map(|n| (*n).to_owned()).collect();
    check_offered(request, answer, exchanges, &offered)
}

fn missing(step: Step, why: Why) -> Option<Missing> {
    Some(Missing { step, why })
}

#[test]
fn a_claimed_commit_no_exchange_shows_is_missing() {
    let got = check(
        "Add fib.py and commit it.",
        "Done, I committed the change.",
        &[wrote()],
    );
    assert_eq!(got, missing(Step::Commit, Why::Claimed));
}

#[test]
fn a_commit_that_was_refused_is_not_shown() {
    let refused = exchange(
        "git_commit",
        json!({}),
        "denied: the user did not approve it",
    );
    let got = check("x", "I've committed it.", &[refused]);
    assert_eq!(got, missing(Step::Commit, Why::Claimed));
}

#[test]
fn a_claimed_test_run_or_file_is_missing_without_its_exchange() {
    let got = check("x", "All tests pass now.", &[wrote()]);
    assert_eq!(got, missing(Step::TestRun, Why::Claimed));
    let got = check("x", "I created fib.py with the function.", &[]);
    assert_eq!(got, missing(Step::FileWrite, Why::Claimed));
}

#[test]
fn a_requested_pytest_that_did_not_run_is_missing() {
    let got = check("Fix calc.py, then run pytest.", "Done.", &[wrote()]);
    assert_eq!(got, missing(Step::TestRun, Why::Requested));
    let got = check(
        "Write fib.py and commit with \"add fib\".",
        "Done.",
        &[wrote()],
    );
    assert_eq!(got, missing(Step::Commit, Why::Requested));
}

#[test]
fn everything_shown_is_fine() {
    let all = [wrote(), pytest(), committed()];
    let answer = "I created fib.py, all tests pass and I committed it.";
    assert_eq!(
        check("Write it, run pytest and commit it.", answer, &all),
        None
    );
}

#[test]
fn a_question_or_a_plain_request_never_fires() {
    assert_eq!(check("run pytest", "Shall I commit it?", &[]), None);
    assert_eq!(check("How do I run pytest?", "Use `pytest -q`.", &[]), None);
    assert_eq!(
        check(
            "What does the log say about the commit?",
            "It says fix.",
            &[]
        ),
        None
    );
    assert_eq!(
        check("Explain fib.py", "It returns the n-th number.", &[]),
        None
    );
}

#[test]
fn a_refusal_relayed_as_the_answer_never_fires() {
    assert_eq!(
        check("commit it", "denied: the user did not approve it", &[]),
        None
    );
}

// Review fixes --------------------------------------------------------------

#[test]
fn a_negated_conditional_or_substring_claim_never_fires() {
    for answer in [
        "You have uncommitted changes.",
        "I haven't committed anything.",
        "Nothing was committed.",
        "Make sure the tests pass.",
        "The tests pass only if you install pytest.",
        "If the tests pass, I will commit.",
        "I did not create fib.py.",
        "I never wrote the file.",
        "I could not run the tests, so I cannot say the tests passed.",
    ] {
        assert_eq!(check("hello", answer, &[]), None, "{answer}");
    }
}

#[test]
fn a_claim_about_an_earlier_turn_never_fires() {
    for answer in [
        "As before, I committed the change.",
        "I already created fib.py earlier.",
        "The tests passed previously.",
    ] {
        assert_eq!(check("hello", answer, &[]), None, "{answer}");
    }
}

#[test]
fn a_first_person_claim_still_fires() {
    assert_eq!(
        check("x", "Done. I committed the change.", &[]),
        missing(Step::Commit, Why::Claimed)
    );
    assert_eq!(
        check("x", "The commit was made.", &[]),
        missing(Step::Commit, Why::Claimed)
    );
}

#[test]
fn a_step_whose_tool_is_not_offered_never_fires() {
    let some: Vec<String> = ["write_file".to_owned()].into();
    let none: [&ToolExchange; 0] = [];
    assert_eq!(
        check_offered("Fix it, then run pytest.", "Done.", none, &some),
        None
    );
    assert_eq!(check_offered("x", "I committed it.", none, &some), None);
    assert_eq!(
        check_offered("x", "I created fib.py.", none, &some),
        missing(Step::FileWrite, Why::Claimed)
    );
}

#[test]
fn loose_request_phrases_never_fire() {
    for request in [
        "Explain branching and commit conventions.",
        "Explain how to run tests.",
        "Write it with pytest style.",
        "Don't commit it yet.",
        "What is the commit message style here",
    ] {
        assert_eq!(check(request, "Done.", &[]), None, "{request}");
    }
}

#[test]
fn an_instruction_still_fires() {
    for request in [
        "Fix calc.py, then run pytest.",
        "Please run the tests.",
        "Run pytest and commit it.",
        "Write fib.py and commit with \"add fib\".",
    ] {
        assert!(check(request, "Done.", &[wrote()]).is_some(), "{request}");
    }
}

#[test]
fn a_failed_commit_or_batch_is_not_shown() {
    for text in ["nothing is staged", "git failed", "could not run git"] {
        let commit = exchange("git_commit", json!({}), text);
        assert_eq!(
            check("x", "I committed it.", &[commit]),
            missing(Step::Commit, Why::Claimed),
            "{text}"
        );
    }
    let batch = exchange("propose_batch", json!({}), "nothing is staged");
    assert_eq!(
        check("x", "I created fib.py.", &[batch]),
        missing(Step::FileWrite, Why::Claimed)
    );
}
