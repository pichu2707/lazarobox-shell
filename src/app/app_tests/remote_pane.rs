//! A pane whose program is a session on another machine (#654): the question
//! of a command, the line of one that was typed and the screen all say where.

use super::tool_approval::{announce, pending, run};
use super::tool_run::{chat_mut, chat_of, run_live};
use super::*;
use crate::core::ai::{
    chat::{
        Entry,
        approval::{ApprovalAsk, RunPolicy, TURNED_REMOTE},
    },
    config::ApprovalMode,
    tools::remote::Remote,
};

fn devbox() -> Remote {
    Remote {
        host: Some("devbox".to_owned()),
        user: Some("ana".to_owned()),
    }
}

fn becomes(a: &mut App, remote: Option<Remote>) {
    a.update(AppEvent::Remote(PaneId::FIRST, remote));
}

fn prompt(a: &App) -> (String, Option<String>) {
    let prompt = a.approval_prompt(id2()).unwrap();
    (prompt.target, prompt.notice)
}

fn lines(a: &App) -> Vec<String> {
    (chat_of(a).entries().iter())
        .filter_map(|e| match e {
            Entry::System(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_question_says_the_host_the_command_will_run_on() {
    for mode in [ApprovalMode::Run, ApprovalMode::Ask] {
        let (mut a, turn) = run_live();
        chat_mut(&mut a).set_approval_mode(mode);
        becomes(&mut a, Some(devbox()));
        announce(&mut a, turn, 1, run("cargo build"));
        let (target, notice) = prompt(&a);
        assert!(target.ends_with("in pane 1 (on ana@devbox)"), "{target}");
        assert_eq!(
            notice.as_deref(),
            Some("The command runs on ana@devbox, not this machine")
        );
    }
}

#[test]
fn an_unreadable_host_is_another_machine() {
    let (mut a, turn) = run_live();
    becomes(&mut a, Some(Remote::default()));
    announce(&mut a, turn, 1, run("cargo build"));
    assert_eq!(
        prompt(&a).1.as_deref(),
        Some("The command runs on another machine")
    );
}

// What the user read is not what `y` would do: the answer is not taken, and
// the question shows the new place.
#[test]
fn a_pane_that_turns_remote_under_a_question_asks_again() {
    let (mut a, turn) = run_live();
    announce(&mut a, turn, 1, run("cargo build"));
    assert_eq!(prompt(&a).1, None);
    becomes(&mut a, Some(devbox()));
    assert_eq!(a.update(key('y')), vec![], "a y for the old question");
    assert!(pending(&a).is_some());
    assert!(prompt(&a).1.is_some());
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    assert!(!a.update(key('y')).is_empty(), "the new one is answered");
}

#[test]
fn a_pane_that_comes_back_under_a_question_asks_again_too() {
    let (mut a, turn) = run_live();
    becomes(&mut a, Some(devbox()));
    announce(&mut a, turn, 1, run("cargo build"));
    becomes(&mut a, None);
    assert_eq!(a.update(key('y')), vec![]);
    assert_eq!(prompt(&a).1, None);
}

#[test]
fn a_command_typed_into_a_remote_pane_says_the_host() {
    let (mut a, turn) = run_live();
    chat_mut(&mut a).set_approval_mode(ApprovalMode::Ask);
    becomes(&mut a, Some(devbox()));
    // Two lines are never run on `y`: the command is typed.
    a.run_policy = RunPolicy { y_runs: false };
    announce(&mut a, turn, 1, run("cargo build"));
    a.update(key('y'));
    let said = lines(&a);
    assert!(
        said.iter()
            .any(|line| line.starts_with("sent to pane 1 (on ana@devbox); press Enter")),
        "{said:?}"
    );
}

#[test]
fn the_screen_of_a_remote_pane_starts_with_where_it_is() {
    let (mut a, turn) = run_live();
    super::tool_approval::shell_output(&mut a, b"$ hostname\r\ndevbox\r\n");
    becomes(&mut a, Some(devbox()));
    let ask = ApprovalAsk::Screen {
        pane: 1,
        scrollback: None,
        review: None,
    };
    super::tool_approval::announce_now(&mut a, turn, 1, ask);
    let Some((ApprovalAsk::Screen { review, .. }, _)) = pending(&a) else {
        panic!("no screen question");
    };
    let review = review.expect("frozen");
    let shown = review.text();
    assert!(
        shown.contains("this pane is on ana@devbox, not this machine"),
        "{shown}"
    );
}

// A command that was run on `y` there: its report names the machine.
#[test]
fn the_report_of_a_run_in_a_remote_pane_names_the_machine() {
    let (mut a, turn) = run_live();
    becomes(&mut a, Some(devbox()));
    announce(&mut a, turn, 1, run("cargo build"));
    a.update(key('y'));
    a.update(AppEvent::Pty(
        PaneId::FIRST,
        PtyEvent::Output(b"cargo build\r\nok\r\n$ ".to_vec()),
    ));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let effects = a.update(AppEvent::Run(
        PaneId::FIRST,
        crate::app::RunEvent::Probe {
            foreground: Some(true),
            cwd: Some(LAUNCH.into()),
            echo_off: None,
        },
    ));
    let [Effect::RunDone { report, .. }] = &effects[..] else {
        panic!("no report: {effects:?}");
    };
    assert_eq!(report.on, Some(devbox()));
}

// Leaving this machine always asks: `run` mode sends nothing there by itself,
// also when the pane's own shell is the session (`exec ssh`).
#[test]
fn run_mode_asks_before_any_command_goes_to_another_machine() {
    let (mut a, turn) = run_live();
    becomes(&mut a, Some(devbox()));
    assert_eq!(announce(&mut a, turn, 1, run("cd ~/dev")), vec![]);
    assert!(pending(&a).is_some());
    assert!(prompt(&a).1.is_some(), "the question names the machine");
    assert!(
        matches!(a.update(key('y'))[..], [Effect::AutoRun { .. }]),
        "the user's y runs it"
    );
}

// The pane turned remote while the command was being checked.
#[test]
fn a_checked_command_asks_when_the_pane_turned_remote_meanwhile() {
    let (mut a, turn) = run_live();
    let asked = announce(&mut a, turn, 1, run("cd ~/dev"));
    assert!(matches!(asked[..], [Effect::CheckRun { .. }]), "{asked:?}");
    becomes(&mut a, Some(devbox()));
    assert_eq!(super::tool_run::checked(&mut a, 1), vec![]);
    assert!(pending(&a).is_some());
}

// The write met a machine the question had not named: it asks again.
#[test]
fn a_run_refused_because_the_pane_turned_remote_asks_again() {
    let (mut a, turn) = run_live();
    announce(&mut a, turn, 1, run("cargo build"));
    let ran = a.update(key('y'));
    assert!(matches!(ran[..], [Effect::AutoRun { .. }]), "{ran:?}");
    becomes(&mut a, Some(devbox()));
    let effects = a.update(AppEvent::Run(
        PaneId::FIRST,
        crate::app::RunEvent::NotRun {
            call: crate::core::ai::chat::engine::CallId(1),
            reason: TURNED_REMOTE,
        },
    ));
    assert_eq!(effects, vec![], "nothing is typed");
    assert!(pending(&a).is_some());
    assert!(prompt(&a).1.is_some(), "it names the machine");
}
