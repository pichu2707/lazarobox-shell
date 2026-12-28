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
    // The refusals of a commit with no usable identity, as the host words them.
    use crate::core::ai::tools::git::GitError;
    for why in [GitError::Identity, GitError::IdentityUnset] {
        for can_set in [true, false] {
            let text = why.for_commit(can_set);
            let commit = exchange("git_commit", json!({}), text);
            assert_eq!(
                check("x", "I committed it.", &[commit]),
                missing(Step::Commit, Why::Claimed),
                "{text}"
            );
        }
    }
    let batch = exchange("propose_batch", json!({}), "nothing is staged");
    assert_eq!(
        check("x", "I created fib.py.", &[batch]),
        missing(Step::FileWrite, Why::Claimed)
    );
}

// Pushes and hints (openspec `tool-conditions`) ------------------------------

fn check_push<'a>(
    request: &str,
    answer: &str,
    exchanges: impl IntoIterator<Item = &'a ToolExchange>,
) -> Option<Missing> {
    let mut offered: Vec<String> = ALL.iter().map(|n| (*n).to_owned()).collect();
    offered.extend(["git_push".to_owned(), "run_in_pane".to_owned()]);
    check_offered(request, answer, exchanges, &offered)
}

fn push(result: &str) -> ToolExchange {
    exchange("git_push", json!({}), result)
}

const REFUSED_PUSH: &str = "refused: branch_not_protected: main is protected. Fix: only the user can do this: switch branch";
const UNCONFIRMED_PUSH: &str =
    "unconfirmed: push_answered: the push may or may not have reached it. Fix: run git_fetch";

#[test]
fn a_refused_push_then_i_pushed_it_is_missing() {
    let got = check_push("x", "Done, I pushed the branch.", &[push(REFUSED_PUSH)]);
    assert_eq!(got, missing(Step::Push, Why::Claimed));
    let reminder = got.unwrap().reminder();
    assert!(reminder.contains("pushing the branch"), "{reminder}");
    // Not offered: the step is not live.
    assert_eq!(check("x", "Done, I pushed the branch.", &[]), None);
}

#[test]
fn a_requested_push_that_was_refused_gets_the_reminder() {
    let got = check_push(
        "Commit it and push the branch",
        "Done.",
        &[committed(), push(REFUSED_PUSH)],
    );
    assert_eq!(got, missing(Step::Push, Why::Requested));
}

#[test]
fn unconfirmed_commit_and_push_count_as_done() {
    let commit = exchange(
        "git_commit",
        json!({}),
        "unconfirmed: commit_finished: the commit abc1234 was made. Fix: run git_log",
    );
    let got = check_push(
        "Commit it and push it",
        "I committed it and I pushed it.",
        &[commit, push(UNCONFIRMED_PUSH)],
    );
    assert_eq!(got, None);
}

#[test]
fn unconfirmed_is_never_in_the_refusals() {
    use super::step_check::refused;
    assert!(!refused(UNCONFIRMED_PUSH));
    assert!(!refused(crate::core::ai::tools::hint::UNCONFIRMED));
    assert!(refused(REFUSED_PUSH));
    assert!(refused(crate::core::ai::tools::hint::REFUSED));
}

#[test]
fn a_good_push_counts() {
    for result in [
        "pushed 1 commit to origin/feature",
        "nothing to push: origin/feature is up to date",
    ] {
        assert_eq!(
            check_push("push the branch", "I pushed.", &[push(result)]),
            None,
            "{result}"
        );
    }
}

#[test]
fn todays_push_timeout_text_counts_as_done() {
    let result = "origin.example did not answer in 30 s; the push may or may not have reached it: run git_fetch to check";
    assert_eq!(check_push("x", "I pushed it.", &[push(result)]), None);
}

#[test]
fn a_dropped_result_counts_for_commit_and_push_only() {
    for text in [
        "result dropped: the tool output limit of this turn was reached",
        "the tool failed",
    ] {
        assert_eq!(
            check_push("x", "I pushed it.", &[push(text)]),
            None,
            "{text}"
        );
        let commit = exchange("git_commit", json!({}), text);
        assert_eq!(
            check_push("x", "I committed it.", &[commit]),
            None,
            "{text}"
        );
        let file = exchange("write_file", json!({}), text);
        assert_eq!(
            check_push("x", "I created fib.py.", &[file]),
            missing(Step::FileWrite, Why::Claimed),
            "{text}"
        );
        let run = exchange("run_command", json!({"program": "pytest"}), text);
        assert_eq!(
            check_push("x", "All tests pass.", &[run]),
            missing(Step::TestRun, Why::Claimed),
            "{text}"
        );
    }
}

#[test]
fn a_push_in_a_pane_shows_the_push_step() {
    let pane = exchange(
        "run_in_pane",
        json!({"command": "git push origin feature"}),
        "sent to pane 2",
    );
    assert_eq!(check_push("x", "I pushed it.", &[pane]), None);
    let other = exchange("run_in_pane", json!({"command": "ls"}), "sent to pane 2");
    assert_eq!(
        check_push("x", "I pushed it.", &[other]),
        missing(Step::Push, Why::Claimed)
    );
    let refused_pane = exchange(
        "run_in_pane",
        json!({"command": "git push"}),
        "denied: the user did not approve it",
    );
    assert_eq!(
        check_push("x", "I pushed it.", &[refused_pane]),
        missing(Step::Push, Why::Claimed)
    );
}

#[test]
fn a_refused_batch_is_not_a_written_file() {
    let batch = exchange(
        "propose_batch",
        json!({}),
        "refused: 1 path changed since the review, nothing was written:\n/h/p/a",
    );
    assert_eq!(
        check("x", "I created the file.", &[batch]),
        missing(Step::FileWrite, Why::Claimed)
    );
}

#[test]
fn push_claims_and_requests_in_english_and_spanish() {
    for answer in [
        "I pushed it",
        "I've pushed it",
        "I have pushed it",
        "Committed and pushed",
        "The branch was pushed",
        "The branch has been pushed",
        "The commit was pushed",
        "The changes were pushed",
        "The changes have been pushed",
        "The commits were pushed",
        "He hecho push",
        "He hecho el push",
        "Hice push",
        "Hice el push",
        "He pusheado la rama",
        "He subido los cambios",
        "He subido la rama",
        "He subido el commit",
        "Subí los cambios",
    ] {
        assert_eq!(
            check_push("x", answer, &[]),
            missing(Step::Push, Why::Claimed),
            "{answer}"
        );
    }
    for request in [
        "push the branch",
        "Push the changes",
        "push the commit",
        "push to origin",
        "push it to origin",
        "git push",
        "Fix it, then push",
        "push it",
        "push them",
        "push this",
        "haz push",
        "haz un push",
        "haz el push",
        "sube los cambios",
        "sube la rama",
        "sube el commit",
        "Please push the branch.",
    ] {
        assert_eq!(
            check_push(request, "Done.", &[]),
            missing(Step::Push, Why::Requested),
            "{request}"
        );
    }
}

#[test]
fn a_spanish_commit_and_push_request_names_the_push_when_the_commit_is_shown() {
    assert_eq!(
        check_push("haz commit y push", "Listo.", &[committed()]),
        missing(Step::Push, Why::Requested)
    );
}

#[test]
fn push_false_positives_do_not_fire() {
    for answer in [
        "I will push it onto the stack",
        "The value was pushed to the array.",
        "He subido el límite a 10.",
        "I have not pushed it.",
        "If it works I pushed nothing",
    ] {
        assert_eq!(check_push("hello", answer, &[]), None, "{answer}");
    }
    for request in [
        "push it onto the stack",
        "Explain how git push works.",
        "Don't push it yet.",
        "push the button",
        "What would push the branch?",
    ] {
        assert_eq!(check_push(request, "Done.", &[]), None, "{request}");
    }
    assert_eq!(check_push("x", "Shall I push the branch?", &[]), None);
    assert_eq!(
        check_push("push", "refused: on_branch: HEAD is detached. Fix: x", &[]),
        None
    );
}

// Review fixes of PR 1 ------------------------------------------------------

#[test]
fn a_bare_first_person_push_needs_a_git_object_or_the_end_of_the_clause() {
    for answer in [
        "I pushed back on that idea.",
        "I pushed a notification to the user.",
        "I pushed the value onto the stack.",
        "After I pushed, CI ran.",
        "I pushed the stash.",
        "I pushed it onto the stack.",
        "He pusheado el valor a la pila.",
        "I already pushed it.",
        "I already pushed.",
        "Ya he pusheado la rama.",
        "The branch has been pushed already.",
        "I pushed it, but it failed.",
        "I pushed it but it was rejected.",
        "I pushed the branch, but the remote refused.",
        "He pusheado la rama pero falló.",
        "He pusheado la rama, rechazado.",
        "He pusheado, pero fue rechazada.",
    ] {
        assert_eq!(check_push("hello", answer, &[]), None, "{answer}");
    }
    for answer in [
        "I pushed.",
        "Done, I pushed.",
        "I pushed it.",
        "I've pushed the branch to origin.",
        "I have pushed the changes.",
        "I pushed it to origin and the build is green.",
        "He pusheado.",
        "He pusheado la rama a origin.",
        "I just pushed it.",
    ] {
        assert_eq!(
            check_push("hello", answer, &[]),
            missing(Step::Push, Why::Claimed),
            "{answer}"
        );
    }
}

#[test]
fn a_negation_carries_to_the_clauses_after_it() {
    for request in [
        "Don't commit and push",
        "Do not commit and push.",
        "Don't commit, push or run pytest",
        "no hagas commit y push",
        "sin commit ni push",
        "Never commit and push it",
    ] {
        assert_eq!(check_push(request, "Done.", &[]), None, "{request}");
    }
    assert_eq!(
        check_push("Don't push, just commit", "Done.", &[]),
        missing(Step::Commit, Why::Requested)
    );
    assert_eq!(
        check_push("Don't commit. Push the branch.", "Done.", &[]),
        missing(Step::Push, Why::Requested)
    );
    assert_eq!(
        check_push(
            "Write fib.py but don't commit it, run pytest",
            "Done.",
            &[wrote()]
        ),
        missing(Step::TestRun, Why::Requested)
    );
}

#[test]
fn a_pane_push_is_read_as_words() {
    for command in [
        "git push",
        "git  push origin main",
        "git -C . push",
        "git -C '/my repo' push",
        "git --no-pager push",
        "git -c user.name=x push",
        "cd x && git push",
        "make; git push origin HEAD",
        "GIT_SSH_COMMAND=ssh git push",
        "env GIT_TRACE=1 git push",
        "sudo git push",
        "command git push",
        "/usr/bin/git push",
        "(git push)",
        "{ git push; }",
        "if true; then git push; fi",
        "ssh host 'git push'",
        "git commit -n -m x && git push",
        "git push && echo --dry-run",
        // Losing a claim is the safe direction: these count as a push.
        "git \\\n push",
        "git \\\n -C x push",
        "git \\\r\n push",
        "echo `git push`",
        "git push -n",
        "git stash push",
        "echo git push",
    ] {
        let pane = exchange(
            "run_in_pane",
            json!({ "command": command }),
            "sent to pane 2",
        );
        assert_eq!(check_push("x", "I pushed it.", &[pane]), None, "{command}");
    }
    for command in [
        "git push --dry-run",
        "git push origin --dry-run",
        "make push",
        "git pushd",
        "git status",
        "ls",
    ] {
        let pane = exchange(
            "run_in_pane",
            json!({ "command": command }),
            "sent to pane 2",
        );
        assert_eq!(
            check_push("x", "I pushed it.", &[pane]),
            missing(Step::Push, Why::Claimed),
            "{command}"
        );
    }
}

#[test]
fn more_push_requests_are_read() {
    for request in [
        "push this branch",
        "push origin main",
        "push my changes to github",
        "commit the changes and push them to origin",
    ] {
        assert!(
            check_push(request, "Done.", &[committed()]).is_some(),
            "{request}"
        );
    }
    assert_eq!(
        check_push(
            "commit the changes and push them to origin",
            "Done.",
            &[committed()]
        ),
        missing(Step::Push, Why::Requested)
    );
}

// Spec "Other results unchanged": a result of another tool is no hint.
#[test]
fn other_results_carry_no_marker() {
    use crate::core::ai::tools::hint::{REFUSED, UNCONFIRMED};
    for result in [
        "staged fib.py",
        "committed abc123",
        "exit code 0 after 0.4s\n1 passed",
        "nothing is staged",
        "git failed",
        "denied: the user did not approve it",
    ] {
        assert!(
            !result.starts_with(REFUSED) && !result.starts_with(UNCONFIRMED),
            "{result}"
        );
    }
}

#[test]
fn a_negation_does_not_silence_a_new_request() {
    for (request, step) in [
        ("no, commit it", Step::Commit),
        ("No, haz commit", Step::Commit),
        ("no problem, commit", Step::Commit),
        ("no, run pytest", Step::TestRun),
        ("not yet, run pytest", Step::TestRun),
        ("don't change anything else, commit", Step::Commit),
        ("don't touch the tests, run pytest", Step::TestRun),
        ("do not commit, run the tests", Step::TestRun),
        ("no hagas commit, ejecuta pytest", Step::TestRun),
        ("don't push, commit", Step::Commit),
        ("no hagas push, haz commit", Step::Commit),
        ("Write the file, no tests, commit", Step::Commit),
    ] {
        assert_eq!(
            check_push(request, "Done.", &[]),
            missing(step, Why::Requested),
            "{request}"
        );
    }
    for request in [
        "Don't commit and push",
        "Don't commit or push",
        "sin commit ni push",
        "no hagas commit y push",
        "no hagas commit, ni push",
        "Don't commit and run pytest",
    ] {
        assert_eq!(check_push(request, "Done.", &[]), None, "{request}");
    }
}

// Known limit: a comma ends a negation, so a negated list of commas asks for
// what follows. The coordinator accepts it over silencing "no, commit it".
#[test]
fn a_negated_comma_list_is_a_known_limit() {
    assert_eq!(
        check_push("don't commit, push, or run the tests", "Done.", &[]),
        missing(Step::Push, Why::Requested)
    );
}

/// (test run asked, commit asked) for a request, as the check gives it with
/// only that tool offered and nothing shown.
fn asks(request: &str) -> (bool, bool) {
    let none: [&ToolExchange; 0] = [];
    let asks = |tool: &str| check_offered(request, "Done.", none, &[tool.to_owned()]).is_some();
    (asks("run_command"), asks("git_commit"))
}

type Asked = (bool, bool);

/// Requests for files, tests and commits; the values are what `origin/main`
/// (88af70b7) gave, taken by running its step check.
const AS_ON_MAIN: &[(&str, bool, bool)] = &[
    ("Fix calc.py, then run pytest.", true, false),
    ("Please run the tests.", true, false),
    ("Run pytest and commit it.", true, true),
    ("Write fib.py and commit with \"add fib\"", false, true),
    ("Explain branching and commit conventions.", false, false),
    ("Explain how to run tests.", false, false),
    ("Write it with pytest style.", false, false),
    ("Don't commit it yet.", false, false),
    ("What is the commit message style here", false, false),
    ("Add fib.py and commit it.", false, true),
    ("commit", false, true),
    ("Commit the changes", false, true),
    ("commit it", false, true),
    ("make a commit", false, true),
    ("create a commit", false, true),
    ("haz un commit", false, true),
    ("haz commit", false, true),
    ("Ejecuta los tests", true, false),
    ("ejecuta pytest y haz commit", true, false),
    ("corre los tests, luego haz commit", true, true),
    ("run the tests, then commit", true, true),
    ("Write fib.py, run the tests and commit it.", true, true),
    ("no, commit it", false, true),
    ("No, haz commit", false, true),
    ("no problem, commit", false, true),
    ("no, run pytest", true, false),
    ("not yet, run pytest", true, false),
    ("don't change anything else, commit", false, true),
    ("don't touch the tests, run pytest", true, false),
    ("do not commit, run the tests", true, false),
    ("no hagas commit, ejecuta pytest", true, false),
    ("don't push, commit", false, true),
    ("no hagas push, haz commit", false, true),
    ("Don't commit and push", false, false),
    ("sin commit ni push", false, false),
    ("Don't commit, push or run pytest", false, false),
    ("Don't commit and then run pytest", true, false),
    ("Don't commit. Run pytest.", true, false),
    ("Never commit, run the tests", true, false),
    ("nunca hagas commit, corre los tests", true, false),
    ("Fix it but commit nothing, run pytest", true, false),
    ("Write fib.py but don't commit it, run pytest", true, false),
    ("Write fib.py and don't commit it", false, false),
    ("run pytest or commit it", true, false),
    ("please commit, and run the tests", true, true),
    ("Also commit it", false, true),
    ("Now run pytest", true, false),
    ("Finally commit the change", false, true),
    ("Run the tests. Don't commit.", true, false),
    ("Don't commit. Commit it.", false, true),
    (
        "Refactor calc.py and don't run the tests, commit it",
        false,
        true,
    ),
    ("no commit, run pytest", true, false),
    ("sin commit, ejecuta pytest", true, false),
    ("Write the file, no tests, commit", false, true),
];

/// The only differences from main: a negation that goes on through a joining
/// word, and the filler words `just`, `only`, `but`, `solo`, `pero`.
/// (request, main, now)
const CHANGED: &[(&str, Asked, Asked)] = &[
    ("Don't commit and run pytest", (true, false), (false, false)),
    ("just commit", (false, false), (false, true)),
    ("only run pytest", (false, false), (true, false)),
    ("Don't push, just commit", (false, false), (false, true)),
    (
        "Don't run the tests, just commit it",
        (false, false),
        (false, true),
    ),
    (
        "no hagas commit, solo ejecuta pytest",
        (false, false),
        (true, false),
    ),
];

#[test]
fn requests_for_files_tests_and_commits_are_as_on_main() {
    for (request, test, commit) in AS_ON_MAIN {
        assert_eq!(asks(request), (*test, *commit), "{request}");
    }
    for (request, _, now) in CHANGED {
        assert_eq!(asks(request), *now, "{request}");
    }
}

#[test]
fn a_test_run_by_run_shell_counts_and_another_line_does_not() {
    let ran = |command: &str| {
        let e = exchange(
            "run_shell",
            json!({"command": command}),
            "exit code 0 after 0.4s\n2 passed",
        );
        let offered = ["write_file".to_owned(), "run_shell".to_owned()];
        check_offered("x", "I ran the tests.", [&e], &offered)
    };
    for line in ["cargo test", "cd a && npm test 2>&1 | tail -5"] {
        assert_eq!(ran(line), None, "{line}");
    }
    for line in ["echo test", "ls tests", "cat unittest.py"] {
        assert_eq!(ran(line), missing(Step::TestRun, Why::Claimed), "{line}");
    }
}
