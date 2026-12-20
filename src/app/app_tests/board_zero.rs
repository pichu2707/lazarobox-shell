//! Starting from zero on the board: a folder with no git repo keeps the board
//! open and `+` offers `git init` with an empty first commit; a repo with no
//! commit offers the commit before a worktree. Nothing runs without a `y`.

use super::tasks::{answer, commit_checks, commits, enter, found, launchable, loads, own, prompt};
use super::*;
use crate::core::{
    ai::memory::local::port::{LocalCmd, TasksReply},
    tasks::{
        launch::{TaskGitCmd, TaskGitReply},
        store::Store,
    },
};

const FOLDER: &str = "/home/ana/my-project";
const NO_REPO_HERE: &str = "no git repo here: + makes one with git init";
const ASK_INIT: &str =
    "git init my-project with an empty first commit? y runs it, other keys cancel";
const ASK_COMMIT: &str =
    "the repo has no commits yet; make an empty first commit? y makes it, other keys cancel";
const PREPARING: &str = "tasks: preparing the repo…";
const NOTHING_MADE: &str = "tasks: nothing was made";

/// A board opened in a folder with no git repo.
fn bare() -> App {
    let mut a = launched(80, 25).with_env(Some("/bin/zsh"), None, FOLDER.into());
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(seq, PaneId::FIRST, TasksReply::NoRepo));
    a
}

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

fn board_text(a: &App) -> String {
    super::orchestra_toggle::screen_at(a, 80, 25)
}

#[test]
fn a_folder_with_no_repo_keeps_the_board_open_and_says_what_plus_does() {
    let a = bare();
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.board().is_some());
    assert_eq!(a.notice(), Some(NO_REPO_HERE));
    insta::assert_snapshot!("board_zero_no_repo", board_text(&a));
}

#[test]
fn plus_asks_first_and_only_y_prepares_the_folder() {
    let mut a = bare();
    let effects = a.update(key('+'));
    assert!(prepares(&effects).is_empty(), "{effects:?}");
    assert_eq!(prompt(&a).as_deref(), Some(ASK_INIT));
    insta::assert_snapshot!("board_zero_ask_init", board_text(&a));
    let effects = a.update(key('y'));
    assert_eq!(prepares(&effects), [(own(&a), FOLDER.to_owned())]);
    assert_eq!((prompt(&a), a.notice()), (None, Some(PREPARING)));
    // Asked again while git runs: said, and nothing more is sent.
    let_go();
    assert!(prepares(&a.update(key('+'))).is_empty());
    assert_eq!(prompt(&a), None);
    assert!(a.notice().is_some_and(|n| n.contains("still preparing")));
}

#[test]
fn another_key_cancels_and_a_held_one_does_nothing() {
    let mut a = bare();
    a.update(key('+'));
    // The repeats of `+` keep the question; they never answer it.
    assert!(prepares(&a.update(repeat('+'))).is_empty());
    assert_eq!(prompt(&a).as_deref(), Some(ASK_INIT));
    let effects = a.update(key('x'));
    assert!(prepares(&effects).is_empty());
    assert_eq!((prompt(&a), a.notice()), (None, Some(NOTHING_MADE)));
    // A held `y` on the board alone opens nothing and prepares nothing.
    assert!(prepares(&a.update(repeat('y'))).is_empty());
}

#[test]
fn other_task_keys_on_a_bare_board_say_what_plus_does() {
    let mut a = bare();
    for c in ['r', 's', 'a'] {
        let_go();
        let effects = a.update(key(c));
        assert!(prepares(&effects).is_empty());
        assert_eq!(a.notice(), Some(NO_REPO_HERE), "{c}");
    }
}

#[test]
fn a_prepared_folder_reloads_and_opens_the_new_task_field() {
    let mut a = bare();
    a.update(key('+'));
    a.update(key('y'));
    let seq = own(&a);
    let line = "tasks: made a git repo in my-project with an empty first commit";
    let effects = a.update(prepared(seq, Ok(line)));
    assert_eq!(a.notice(), Some(line));
    let reload = loads(&effects);
    assert!(
        matches!(&reload[..], [LocalCmd::TasksLoad { cwd, .. }] if cwd == FOLDER),
        "{effects:?}"
    );
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(Store::empty()),
    ));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
}

#[test]
fn a_failed_preparation_shows_git_and_opens_nothing() {
    let mut a = bare();
    a.update(key('+'));
    a.update(key('y'));
    let seq = own(&a);
    let why = "tasks: made a git repo in my-project; git could not make the first commit: \
               Author identity unknown; set it with git config --global user.name";
    let effects = a.update(prepared(seq, Err(why)));
    assert_eq!(a.notice(), Some(why));
    // git init may have run: the board reads the folder again.
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(Store::empty()),
    ));
    assert_eq!(prompt(&a), None);
}

#[test]
fn an_answer_for_another_board_is_still_said_but_changes_nothing() {
    let mut a = bare();
    a.update(key('+'));
    a.update(key('y'));
    let effects = a.update(prepared(own(&a) + 9, Err("tasks: git init failed")));
    assert!(loads(&effects).is_empty());
    assert_eq!(a.notice(), Some("tasks: git init failed"));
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

const TOO_BROAD: &str = "tasks: ~ is too broad for a git repo; start lazarobox in a project folder";

#[test]
fn a_bare_board_asks_the_runtime_once_whether_the_folder_can_be_readied() {
    let mut a = launched(80, 25).with_env(Some("/bin/zsh"), None, FOLDER.into());
    press(&mut a, "B");
    let seq = own(&a);
    let effects = a.update(answer(seq, PaneId::FIRST, TasksReply::NoRepo));
    let checks: Vec<_> = (effects.iter())
        .filter(|e| matches!(e, Effect::TaskGit(TaskGitCmd::CheckFolder { seq: s, cwd }) if *s == seq && cwd == FOLDER))
        .collect();
    assert_eq!(checks.len(), 1, "{effects:?}");
}

#[test]
fn a_too_broad_folder_says_why_up_front_and_plus_only_repeats_it() {
    let mut a = bare();
    let refused = Some(TOO_BROAD.to_owned());
    a.update(AppEvent::TaskGit(TaskGitReply::FolderChecked {
        seq: own(&a),
        refused,
    }));
    assert_eq!(a.notice(), Some(TOO_BROAD));
    insta::assert_snapshot!("board_zero_too_broad", board_text(&a));
    let_go();
    assert!(prepares(&a.update(key('+'))).is_empty());
    assert_eq!((prompt(&a), a.notice()), (None, Some(TOO_BROAD)));
}

#[test]
fn a_folder_that_can_be_readied_keeps_the_question() {
    let mut a = bare();
    let seq = own(&a);
    a.update(AppEvent::TaskGit(TaskGitReply::FolderChecked {
        seq,
        refused: None,
    }));
    assert_eq!(a.notice(), Some(NO_REPO_HERE));
    a.update(key('+'));
    assert_eq!(prompt(&a).as_deref(), Some(ASK_INIT));
}

#[test]
fn the_column_fits_at_165_columns() {
    let a = bare();
    let text = super::orchestra_toggle::screen_at(&a, 165, 40);
    assert!(text.contains("no git repo in my-project"), "{text}");
    assert!(text.contains("+ runs git init"), "{text}");
}

#[test]
fn a_reload_that_fails_ends_the_wait_for_the_new_task_field() {
    use crate::core::ai::memory::local::port::Failure;
    let mut a = bare();
    a.update(key('+'));
    a.update(key('y'));
    let seq = own(&a);
    a.update(prepared(
        seq,
        Ok("tasks: made a git repo in my-project with an empty first commit"),
    ));
    let failed = TasksReply::Failed(Failure::Io("disk gone".to_owned()));
    a.update(answer(seq, PaneId::FIRST, failed));
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(Store::empty()),
    ));
    assert_eq!(prompt(&a), None, "a later read opens nothing");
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
