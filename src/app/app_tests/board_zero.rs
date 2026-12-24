//! A repository with no commit: a launch offers the empty first commit before
//! the worktree. Nothing runs without a `y`.

use super::tasks::{commit_checks, commits, enter, found, launchable, prompt};
use super::*;
use crate::core::tasks::launch::{TaskGitCmd, TaskGitReply};

const ASK_COMMIT: &str =
    "the repo has no commits yet; make an empty first commit? y makes it, other keys cancel";
const NOTHING_MADE: &str = "tasks: nothing was made";

fn prepares(effects: &[Effect]) -> Vec<(u64, String)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::TaskGit(TaskGitCmd::Prepare { seq, cwd }) => Some((*seq, cwd.clone())),
            _ => None,
        })
        .collect()
}

fn prepared(seq: u64, made: Result<&str, &str>) -> AppEvent {
    let made = made.map(str::to_owned).map_err(str::to_owned);
    AppEvent::TaskGit(TaskGitReply::Prepared { seq, made })
}

/// The board of `launchable`, with #2's picker chosen and the repo found with
/// no commit: the question of the first commit is open.
fn asked_first_commit() -> App {
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('a'));
    let check = commit_checks(&a.update(enter()));
    a.update(commits(check[0].0, check[0].1, true));
    a
}

#[test]
fn a_repo_with_no_commit_asks_for_one_before_the_worktree() {
    let mut a = asked_first_commit();
    assert_eq!(prompt(&a).as_deref(), Some(ASK_COMMIT));
    // It opened by itself: a key at once may have been typed for else.
    assert!(prepares(&a.update(key('y'))).is_empty());
    assert_eq!(prompt(&a).as_deref(), Some(ASK_COMMIT));
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    let effects = a.update(key('y'));
    let asked = prepares(&effects);
    assert_eq!(asked.len(), 1, "{effects:?}");
    // Made: the launch goes on into the worktree question.
    let made = "tasks: empty first commit made";
    a.update(prepared(asked[0].0, Ok(made)));
    assert_eq!(a.notice(), Some(made));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
    // And y there creates the worktree, as for any launch.
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    let effects = a.update(key('y'));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::TaskGit(TaskGitCmd::Add { .. })))
    );
}

#[test]
fn n_on_the_first_commit_question_cancels_with_a_notice() {
    let mut a = asked_first_commit();
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    assert!(prepares(&a.update(key('n'))).is_empty());
    assert_eq!((prompt(&a), a.notice()), (None, Some(NOTHING_MADE)));
}

#[test]
fn a_failed_first_commit_is_said_and_the_launch_stops() {
    let mut a = found(asked_first_commit(), &["claude"]);
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    let asked = prepares(&a.update(key('y')));
    let why = "tasks: git could not make the first commit: gpg failed to sign the data";
    let effects = a.update(prepared(asked[0].0, Err(why)));
    assert!(commit_checks(&effects).is_empty());
    assert_eq!((prompt(&a), a.notice()), (None, Some(why)));
}

#[test]
fn esc_cancels_the_first_commit_question_at_once() {
    let mut a = asked_first_commit();
    assert!(prepares(&a.update(esc())).is_empty());
    assert_eq!((prompt(&a), a.notice()), (None, Some(NOTHING_MADE)));
}

/// The first commit asked for #2's launch and `y` pressed: git runs.
fn committing() -> (App, u64) {
    let mut a = asked_first_commit();
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    let asked = prepares(&a.update(key('y')));
    (a, asked[0].0)
}

#[test]
fn a_commit_made_while_the_user_is_elsewhere_says_to_launch_again() {
    let (mut a, seq) = committing();
    let_go();
    a.update(key('+'));
    a.update(prepared(seq, Ok("tasks: empty first commit made")));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
    assert_eq!(
        a.notice(),
        Some("tasks: #2: the first commit is made; launch it again")
    );
}

#[test]
fn the_worktree_question_after_the_commit_takes_no_key_for_a_moment() {
    let (mut a, seq) = committing();
    a.update(prepared(seq, Ok("tasks: empty first commit made")));
    // A second `y` typed while git was slow does not answer it.
    let_go();
    let adds = |effects: &[Effect]| {
        (effects.iter())
            .filter(|e| matches!(e, Effect::TaskGit(TaskGitCmd::Add { .. })))
            .count()
    };
    assert_eq!(adds(&a.update(key('y'))), 0);
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    assert_eq!(adds(&a.update(key('y'))), 1);
}
