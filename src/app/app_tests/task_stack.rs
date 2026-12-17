//! Stacked worktrees (task-deps D5): the Start prompt offers `f` for a task
//! with one open blocker that has a task branch, the creation records the
//! blocker's branch as its base, cleanup names the stack, and a blocker that
//! finishes says what is built on it.

use super::tasks::{
    at, cleaned, cleanups, git_cmds, launchable_with, merged_reply, merges, open_merge, prompt,
    selected, settled, store, the_save,
};
use super::*;
use crate::core::ai::memory::local::port::{LocalCmd, TasksReply};
use crate::core::tasks::{
    Task, TaskId, TaskState,
    cleanup::{Reason, Verdict as Clearance},
    launch::{TaskGitCmd, TaskGitReply},
    merge::Found,
    stack::Stack,
    store::Store,
};

/// #1 `api` is doing on `task/1-api`; #2 `ui` waits on it and has no worktree.
fn waiting_store() -> Store {
    let mut store = store(&["api", "ui"]);
    let api = &mut store.tasks[0];
    api.state = TaskState::Doing;
    api.branch = Some("task/1-api".to_owned());
    api.base = Some("main".to_owned());
    api.worktree = Some("/w/app-task-1-api".to_owned());
    store.tasks[1].blocked_by = vec![TaskId(1)];
    store
}

/// Moves the selection to `id`.
fn pick(a: &mut App, id: u32) {
    for _ in 0..8 {
        if selected(a) == Some(TaskId(id)) {
            return;
        }
        a.update_settled(key('j'));
    }
    assert_eq!(
        selected(a),
        Some(TaskId(id)),
        "the task is not on the board"
    );
}

/// The Start prompt of #2 on `store`.
fn starting(store: Store) -> App {
    let mut a = launchable_with(store);
    pick(&mut a, 2);
    a.update_settled(key('s'));
    a
}

fn api() -> Stack {
    Stack {
        id: TaskId(1),
        branch: "task/1-api".to_owned(),
    }
}

fn add_cmd(effects: &[Effect]) -> TaskGitCmd {
    let mut adds = git_cmds(effects)
        .into_iter()
        .filter(|c| matches!(c, TaskGitCmd::Add { .. }));
    let add = adds.next().expect("an Add command");
    assert!(adds.next().is_none());
    add
}

fn saves_of(effects: &[Effect]) -> Vec<&Effect> {
    let save = |e: &&Effect| matches!(e, Effect::LocalMemory(LocalCmd::TasksSave { .. }));
    effects.iter().filter(save).collect()
}

fn from_of(effects: &[Effect]) -> Option<Stack> {
    match add_cmd(effects) {
        TaskGitCmd::Add { from, .. } => from,
        _ => unreachable!(),
    }
}

#[test]
fn f_offered_only_one_open_blocker_with_branch() {
    let line = prompt(&starting(waiting_store())).unwrap();
    assert!(line.starts_with("worktree for #2?"), "{line}");
    assert!(
        line.contains("y creates, f creates it from #1's branch, other keys cancel"),
        "{line}"
    );
    let not_offered = |store: Store, why: &str| {
        let line = prompt(&starting(store)).unwrap();
        assert!(line.contains("y creates"), "{why}: {line}");
        assert!(!line.contains("f creates"), "{why}: {line}");
    };
    // The blocker is done, has no branch, or its branch is not a task branch.
    let mut done = waiting_store();
    done.tasks[0].state = TaskState::Done;
    not_offered(done, "done");
    let mut bare = waiting_store();
    bare.tasks[0].branch = None;
    not_offered(bare, "no branch");
    let mut foreign = waiting_store();
    foreign.tasks[0].branch = Some("main".to_owned());
    not_offered(foreign, "not a task branch");
    // Nothing to build on, and two to choose from.
    let mut free = waiting_store();
    free.tasks[1].blocked_by.clear();
    not_offered(free, "no blockers");
    let mut two = waiting_store();
    let mut third = Task::new(TaskId(3), "docs", 10).unwrap();
    third.state = TaskState::Review;
    third.branch = Some("task/3-docs".to_owned());
    two.tasks.push(third);
    two.tasks[1].blocked_by.push(TaskId(3));
    not_offered(two, "two blockers");
}

#[test]
fn f_creates_from_the_blockers_branch() {
    let mut a = starting(waiting_store());
    let effects = a.update_settled(key('f'));
    assert_eq!(from_of(&effects), Some(api()));
    assert_eq!(prompt(&a), None, "the prompt closed");
}

#[test]
fn y_still_creates_from_the_repo_base() {
    let mut a = starting(waiting_store());
    let effects = a.update_settled(key('y'));
    assert_eq!(from_of(&effects), None);
}

#[test]
fn f_when_it_is_not_offered_cancels_like_any_other_key() {
    let mut free = waiting_store();
    free.tasks[1].blocked_by.clear();
    let mut a = starting(free);
    let effects = a.update_settled(key('f'));
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    assert_eq!(prompt(&a), None);
    assert!(
        a.notice().is_some_and(|n| n.contains("not created")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_held_or_repeated_f_never_creates() {
    // The hold of the key that opened the prompt decides nothing, and a hold of
    // `f` after the press that created acts on no one.
    let mut a = launchable_with(waiting_store());
    pick(&mut a, 2);
    at(&mut a, 5_000, key('s'));
    let held = at(&mut a, 5_010, key('s'));
    assert!(
        git_cmds(&held).is_empty() && prompt(&a).is_some(),
        "{held:?}"
    );
    let first = at(&mut a, 9_000, key('f'));
    assert_eq!(git_cmds(&first).len(), 1, "a new press acts once");
    for ms in [9_010, 9_020, 9_030] {
        let held = at(&mut a, ms, key('f'));
        assert!(git_cmds(&held).is_empty(), "{held:?}");
    }
    assert_eq!(prompt(&a), None);
}

fn added(base: &str, stacked_on: Option<u32>) -> AppEvent {
    AppEvent::TaskGit(TaskGitReply::Added {
        seq: 1,
        id: TaskId(2),
        branch: "task/2-ui".to_owned(),
        path: "/w/app-task-2-ui".to_owned(),
        base: base.to_owned(),
        start: "abc".to_owned(),
        stacked_on: stacked_on.map(TaskId),
    })
}

#[test]
fn a_stacked_creation_records_the_blockers_branch_and_id() {
    let mut a = starting(waiting_store());
    a.update_settled(key('f'));
    let sent = the_save(&a.update(added("task/1-api", Some(1))));
    let ui = sent.tasks.iter().find(|t| t.id == TaskId(2)).unwrap();
    assert_eq!(ui.base.as_deref(), Some("task/1-api"));
    assert_eq!(ui.extra.get("stacked_on"), Some(&serde_json::json!(1)));
    // A creation from the repo base records no stack.
    let mut a = starting(waiting_store());
    a.update_settled(key('y'));
    let sent = the_save(&a.update(added("main", None)));
    let ui = sent.tasks.iter().find(|t| t.id == TaskId(2)).unwrap();
    assert_eq!(ui.base.as_deref(), Some("main"));
    assert!(!ui.extra.contains_key("stacked_on"));
}

#[test]
fn squash_notice_for_stacked_dependents() {
    let mut store = waiting_store();
    store.tasks[1].base = Some("task/1-api".to_owned());
    store.tasks[1].branch = Some("task/2-ui".to_owned());
    store.tasks[1].worktree = Some("/w/app-task-2-ui".to_owned());
    let mut a = launchable_with(store.clone());
    let mut finished = store;
    finished.tasks[0].state = TaskState::Done;
    settled(&mut a, finished);
    let line = a.notice().unwrap_or_default().to_owned();
    assert!(
        line.contains("#2 is built on #1's branch; after a squash merge rebase it onto the base"),
        "{line}"
    );
    assert!(line.contains("#2 is unblocked"), "both are said: {line}");
}

#[test]
fn no_squash_notice_for_an_unstacked_or_cleaned_dependent() {
    let mut unstacked = waiting_store();
    unstacked.tasks[1].base = Some("main".to_owned());
    unstacked.tasks[1].worktree = Some("/w/app-task-2-ui".to_owned());
    let mut cleaned_up = waiting_store();
    cleaned_up.tasks[1].base = None;
    for store in [unstacked, cleaned_up] {
        let mut a = launchable_with(store.clone());
        let mut finished = store;
        finished.tasks[0].state = TaskState::Done;
        settled(&mut a, finished);
        let line = a.notice().unwrap_or_default().to_owned();
        assert!(!line.contains("squash"), "{line}");
    }
}

/// #1 and #2 are done with a worktree each, and #2 is built on #1.
fn stacked_done() -> Store {
    let mut store = waiting_store();
    for (n, task) in store.tasks.iter_mut().enumerate() {
        task.state = TaskState::Done;
        task.branch = Some(format!("task/{}-x", n + 1));
        task.worktree = Some(format!("/w/app-task-{}-x", n + 1));
        task.base = Some("main".to_owned());
    }
    store.tasks[0].branch = Some("task/1-api".to_owned());
    store.tasks[1].base = Some("task/1-api".to_owned());
    store
}

#[test]
fn cleanup_names_the_stack_and_the_tasks_built_on_it() {
    let mut a = launchable_with(stacked_done());
    pick(&mut a, 1);
    let (_, clean, ..) = cleanups(&a.update_settled(key('c'))).remove(0);
    assert_eq!(clean.id, TaskId(1));
    assert_eq!(clean.dependents, [TaskId(2)]);
    assert_eq!(clean.stacked, None, "its own base is the repo's");
    let mut a = launchable_with(stacked_done());
    pick(&mut a, 2);
    let (_, clean, ..) = cleanups(&a.update_settled(key('c'))).remove(0);
    assert_eq!(clean.id, TaskId(2));
    assert_eq!(clean.stacked.as_deref(), Some("task/1-api"));
    assert!(clean.dependents.is_empty());
}

#[test]
fn the_confirmation_says_what_is_built_on_the_task() {
    let mut a = launchable_with(stacked_done());
    pick(&mut a, 1);
    let (seq, ..) = cleanups(&a.update_settled(key('c'))).remove(0);
    let why = vec![Reason::Dependents(vec![TaskId(2)])];
    a.update(cleaned(seq, 1, Clearance::Refuse(why), None));
    let line = prompt(&a).unwrap();
    assert!(
        line.starts_with("#1 cannot be removed: tasks built on it: #2"),
        "{line}"
    );
}

#[test]
fn a_pr_merged_into_another_branch_says_which_base_and_moves_nothing() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let effects = a.update(merged_reply(seq, Found::Elsewhere("main".to_owned())));
    assert!(
        saves_of(&effects).is_empty(),
        "nothing is saved: {effects:?}"
    );
    assert_eq!(
        a.notice(),
        Some("tasks: the PR of #1 was merged into another branch, not main")
    );
    assert!(cleanups(&effects).is_empty(), "no cleanup is offered");
}

#[test]
fn stacked_on_comes_from_the_reply_not_from_a_branch_lookup() {
    // The blocker was deleted between the prompt and the creation: the
    // creation still records what it was asked for.
    let mut a = starting(waiting_store());
    a.update_settled(key('f'));
    let mut gone = waiting_store();
    gone.tasks.remove(0);
    a.update(super::tasks::reply(PaneId::FIRST, TasksReply::Loaded(gone)));
    let sent = the_save(&a.update(added("task/1-api", Some(1))));
    let ui = sent.tasks.iter().find(|t| t.id == TaskId(2)).unwrap();
    assert_eq!(ui.base.as_deref(), Some("task/1-api"));
    assert_eq!(ui.extra.get("stacked_on"), Some(&serde_json::json!(1)));
}

#[test]
fn a_branch_that_happens_to_match_the_base_is_no_stack_unless_the_reply_says() {
    let mut a = starting(waiting_store());
    a.update_settled(key('y'));
    // #1's branch is `task/1-api`, and the reply names it as the base, but the
    // creation was not stacked.
    let sent = the_save(&a.update(added("task/1-api", None)));
    let ui = sent.tasks.iter().find(|t| t.id == TaskId(2)).unwrap();
    assert!(!ui.extra.contains_key("stacked_on"));
}

#[test]
fn a_merge_read_from_the_local_refs_says_so() {
    // What a merged PR with no base name falls back to: the refs decide, and
    // the notice says they are as of the last fetch.
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let local = Found::Local {
        tip: "bbb".to_owned(),
        start: Some("aaa".to_owned()),
        ancestor: true,
        here: None,
    };
    a.update(merged_reply(seq, local));
    let line = a.notice().unwrap_or_default().to_owned();
    assert!(line.contains("moving #1 to done"), "{line}");
    assert!(line.contains("as of the last fetch"), "{line}");
}
