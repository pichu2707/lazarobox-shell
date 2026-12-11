//! Stacked worktrees (task-deps D5): a task whose worktree branch was made
//! from another task's branch. Which blocker a creation may build on, which
//! recorded base is another task's branch, and what is built on a branch.
//! Pure: nothing here reads git.

use super::{Task, TaskId, TaskState, launch::refname_ok, store::Store};

/// Every branch of a task starts with this.
pub const PREFIX: &str = "task/";

/// The key of `Task::extra` that holds the task a worktree was stacked on.
pub const STACKED_ON: &str = "stacked_on";

/// The blocker a worktree is made from: its task and its branch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Stack {
    pub id: TaskId,
    pub branch: String,
}

/// Whether `name` is a branch lazarobox made for a task: the pattern and a ref
/// git accepts. The records are files anyone can edit.
pub fn is_task_branch(name: &str) -> bool {
    name.starts_with(PREFIX) && refname_ok(name)
}

/// The one blocker of `id` that is not done and has a task branch: the stack
/// the creation may offer. With none, or two to choose from, nothing.
pub fn stackable(store: &Store, id: TaskId) -> Option<Stack> {
    let task = store.tasks.iter().find(|t| t.id == id)?;
    let blockers = (task.blocked_by.iter()).filter_map(|b| store.tasks.iter().find(|t| t.id == *b));
    let mut open = blockers
        .filter(|b| b.state != TaskState::Done)
        .filter_map(|b| {
            let branch = b.branch.clone().filter(|n| is_task_branch(n))?;
            Some(Stack { id: b.id, branch })
        });
    let only = open.next()?;
    open.next().is_none().then_some(only)
}

/// The recorded base of `id` when it is the branch of another task, never its
/// own: the one base besides the repo's that cleanup accepts.
pub fn stacked_base(store: &Store, id: TaskId) -> Option<String> {
    let task = store.tasks.iter().find(|t| t.id == id)?;
    let base = task.base.as_deref().filter(|b| is_task_branch(b))?;
    let theirs = |t: &&Task| t.id != id && t.branch.as_deref() == Some(base);
    let own = task.branch.as_deref() == Some(base);
    (!own && store.tasks.iter().any(|t| theirs(&t))).then(|| base.to_owned())
}

/// The other tasks made from the branch of `id` that still have a worktree or
/// a branch.
pub fn built_on(store: &Store, id: TaskId) -> Vec<TaskId> {
    let branch = (store.tasks.iter().find(|t| t.id == id)).and_then(|t| t.branch.as_deref());
    let Some(branch) = branch else {
        return Vec::new();
    };
    let kept = |t: &&Task| t.worktree.is_some() || t.branch.is_some();
    let on = |t: &&Task| t.id != id && t.base.as_deref() == Some(branch);
    let tasks = store.tasks.iter();
    tasks.filter(on).filter(kept).map(|t| t.id).collect()
}

/// What to say when the blockers `finished` are done: a squash merge leaves
/// the tasks built on their branches on commits the base never got.
pub fn squash_line(store: &Store, finished: &[TaskId]) -> Option<String> {
    let parts: Vec<String> = finished
        .iter()
        .filter_map(|id| {
            let on = built_on(store, *id);
            let names: Vec<String> = on.iter().map(|t| format!("#{}", t.0)).collect();
            let verb = if on.len() == 1 { "is" } else { "are" };
            (!on.is_empty()).then(|| {
                let (names, id) = (names.join(", "), id.0);
                format!("{names} {verb} built on #{id}'s branch; after a squash merge rebase it onto the base")
            })
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tasks::{Task, TaskId, TaskState, store::Store};

    fn task(id: u32, state: TaskState, branch: Option<&str>) -> Task {
        let mut task = Task::new(TaskId(id), "t", 10).unwrap();
        task.state = state;
        task.branch = branch.map(str::to_owned);
        task
    }

    /// #5 doing on `task/5-api`, and #7 waiting on it.
    fn waiting() -> Store {
        let mut store = Store::empty();
        store
            .tasks
            .push(task(5, TaskState::Doing, Some("task/5-api")));
        let mut seven = task(7, TaskState::Todo, None);
        seven.blocked_by = vec![TaskId(5)];
        store.tasks.push(seven);
        store
    }

    fn stack_of(id: u32, branch: &str) -> Option<Stack> {
        Some(Stack {
            id: TaskId(id),
            branch: branch.to_owned(),
        })
    }

    #[test]
    fn one_open_blocker_with_a_task_branch_is_offered() {
        assert_eq!(stackable(&waiting(), TaskId(7)), stack_of(5, "task/5-api"));
    }

    #[test]
    fn nothing_is_offered_without_exactly_one_open_blocker_with_a_task_branch() {
        let none = |store: &Store| assert_eq!(stackable(store, TaskId(7)), None);
        // No blockers at all.
        let mut free = waiting();
        free.tasks[1].blocked_by.clear();
        none(&free);
        // A done blocker needs no stacking.
        let mut done = waiting();
        done.tasks[0].state = TaskState::Done;
        none(&done);
        // A blocker with no branch, or one that is not a task branch.
        let mut bare = waiting();
        bare.tasks[0].branch = None;
        none(&bare);
        let mut other = waiting();
        other.tasks[0].branch = Some("main".to_owned());
        none(&other);
        // Two to choose from: no guess.
        let mut two = waiting();
        two.tasks
            .push(task(6, TaskState::Review, Some("task/6-ui")));
        two.tasks[1].blocked_by.push(TaskId(6));
        none(&two);
        // A deleted blocker and a task that is not there.
        let mut gone = waiting();
        gone.tasks[1].blocked_by = vec![TaskId(99)];
        none(&gone);
        assert_eq!(stackable(&waiting(), TaskId(42)), None);
    }

    #[test]
    fn a_done_blocker_beside_an_open_one_leaves_the_open_one() {
        let mut store = waiting();
        store
            .tasks
            .push(task(6, TaskState::Done, Some("task/6-ui")));
        store.tasks[1].blocked_by.push(TaskId(6));
        assert_eq!(stackable(&store, TaskId(7)), stack_of(5, "task/5-api"));
    }

    #[test]
    fn another_tasks_branch_is_a_stacked_base() {
        let mut store = waiting();
        store.tasks[1].base = Some("task/5-api".to_owned());
        assert_eq!(
            stacked_base(&store, TaskId(7)).as_deref(),
            Some("task/5-api")
        );
    }

    #[test]
    fn the_repo_base_the_own_branch_and_an_unknown_ref_are_not_stacked() {
        let mut store = waiting();
        for base in ["main", "origin/main", "../../etc", "task/9-none"] {
            store.tasks[1].base = Some(base.to_owned());
            assert_eq!(stacked_base(&store, TaskId(7)), None, "{base}");
        }
        store.tasks[1].branch = Some("task/7-x".to_owned());
        store.tasks[1].base = Some("task/7-x".to_owned());
        assert_eq!(stacked_base(&store, TaskId(7)), None, "its own branch");
        store.tasks[1].base = None;
        assert_eq!(stacked_base(&store, TaskId(7)), None);
    }

    /// #7 has a worktree on `task/7-x`, built on #5.
    fn stacked() -> Store {
        let mut store = waiting();
        store.tasks[1].base = Some("task/5-api".to_owned());
        store.tasks[1].branch = Some("task/7-x".to_owned());
        store.tasks[1].worktree = Some("/w/app-task-7-x".to_owned());
        store
    }

    #[test]
    fn a_task_with_a_worktree_or_branch_on_the_branch_is_built_on_it() {
        let mut store = stacked();
        assert_eq!(built_on(&store, TaskId(5)), [TaskId(7)]);
        store.tasks[1].worktree = None;
        assert_eq!(built_on(&store, TaskId(5)), [TaskId(7)], "the branch stays");
        store.tasks[1].branch = None;
        assert_eq!(built_on(&store, TaskId(5)), [], "cleaned up");
    }

    #[test]
    fn a_task_that_only_waits_or_is_based_on_the_repo_is_not_built_on() {
        let mut store = stacked();
        store.tasks[1].base = Some("main".to_owned());
        assert_eq!(built_on(&store, TaskId(5)), []);
        // Its own record never counts, and a task with no branch has none.
        let mut own = stacked();
        own.tasks[0].base = Some("task/5-api".to_owned());
        own.tasks[0].worktree = Some("/w/app-task-5-api".to_owned());
        assert_eq!(built_on(&own, TaskId(5)), [TaskId(7)]);
        assert_eq!(built_on(&own, TaskId(7)), []);
        assert_eq!(built_on(&own, TaskId(42)), []);
    }

    #[test]
    fn the_squash_line_names_the_tasks_built_on_a_finished_blocker() {
        let store = stacked();
        assert_eq!(
            squash_line(&store, &[TaskId(5)]).as_deref(),
            Some("#7 is built on #5's branch; after a squash merge rebase it onto the base")
        );
        let mut more = stacked();
        let mut nine = task(9, TaskState::Todo, Some("task/9-y"));
        nine.base = Some("task/5-api".to_owned());
        more.tasks.push(nine);
        assert_eq!(
            squash_line(&more, &[TaskId(5)]).as_deref(),
            Some("#7, #9 are built on #5's branch; after a squash merge rebase it onto the base")
        );
    }

    #[test]
    fn the_squash_line_is_silent_when_nothing_is_built_on_it() {
        assert_eq!(squash_line(&waiting(), &[TaskId(5)]), None);
        assert_eq!(squash_line(&stacked(), &[TaskId(7)]), None);
        assert_eq!(squash_line(&stacked(), &[]), None);
    }

    #[test]
    fn the_squash_line_joins_every_finished_blocker() {
        let mut store = stacked();
        let mut six = task(6, TaskState::Done, Some("task/6-ui"));
        six.worktree = Some("/w/app-task-6-ui".to_owned());
        store.tasks.push(six);
        let mut eight = task(8, TaskState::Todo, Some("task/8-z"));
        eight.base = Some("task/6-ui".to_owned());
        store.tasks.push(eight);
        let line = squash_line(&store, &[TaskId(5), TaskId(6)]).unwrap();
        assert!(line.starts_with("#7 is built on #5's branch; "), "{line}");
        assert!(
            line.contains(" \u{b7} #8 is built on #6's branch; "),
            "{line}"
        );
    }
}
