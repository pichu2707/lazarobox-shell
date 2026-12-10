//! The dependency graph of the board: pure, no IO. An edge is one `blocked_by`
//! entry; "blocked" is derived from the tasks, never stored.

use super::{
    Task, TaskId, TaskState,
    merge::{PrState, pr_seen},
    store::Store,
};

/// Why a blocker still counts as not done, beyond being unfinished.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    /// The task is gone; the edge dangles.
    Deleted,
    /// Its PR was closed without merging.
    Closed,
}

/// A task another one waits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Blocker {
    pub id: TaskId,
    pub mark: Option<Mark>,
}

/// What a task waits on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wait {
    Free,
    Waiting(Vec<Blocker>),
    Cycle,
}

/// Whether `from` reaches `target` along `blocked_by`. Ids that no longer
/// exist are leaves; a visited set keeps the walk linear and ends on a cycle.
fn reaches(store: &Store, from: TaskId, target: TaskId) -> bool {
    let mut seen = vec![from];
    let mut todo = vec![from];
    while let Some(id) = todo.pop() {
        if id == target {
            return true;
        }
        let edges = store
            .tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| &t.blocked_by);
        for next in edges.into_iter().flatten() {
            if !seen.contains(next) {
                seen.push(*next);
                todo.push(*next);
            }
        }
    }
    false
}

/// Whether `task` waiting on `blocker` would close a cycle (a self-edge too).
#[allow(dead_code)] // D2
pub fn would_cycle(store: &Store, task: TaskId, blocker: TaskId) -> bool {
    reaches(store, blocker, task)
}

/// Whether `id` waits, through its own edges, on itself.
pub fn on_cycle(store: &Store, id: TaskId) -> bool {
    let task = store.tasks.iter().find(|t| t.id == id);
    task.is_some_and(|t| t.blocked_by.iter().any(|b| would_cycle(store, id, *b)))
}

/// What `id` waits on: only a `Todo` task waits, and only on blockers that
/// are not `Done`. A missing task is a deleted blocker.
pub fn wait_of(store: &Store, id: TaskId) -> Wait {
    let Some(task) = store.tasks.iter().find(|t| t.id == id) else {
        return Wait::Free;
    };
    if task.state != TaskState::Todo {
        return Wait::Free;
    }
    let mut open = Vec::new();
    for blocker in &task.blocked_by {
        let mark = match store.tasks.iter().find(|t| t.id == *blocker) {
            None => Some(Mark::Deleted),
            Some(t) if t.state == TaskState::Done => continue,
            Some(t) => (pr_seen(t) == Some(PrState::Closed)).then_some(Mark::Closed),
        };
        open.push(Blocker { id: *blocker, mark });
    }
    if open.is_empty() {
        Wait::Free
    } else if on_cycle(store, id) || open.iter().all(|b| on_cycle(store, b.id)) {
        Wait::Cycle
    } else {
        Wait::Waiting(open)
    }
}

/// The tasks blocked in `before` that are `Todo` and free in `after`.
#[allow(dead_code)] // D2
pub fn unblocked(before: &Store, after: &Store) -> Vec<TaskId> {
    let was_blocked = |id: TaskId| {
        let todo = before
            .tasks
            .iter()
            .any(|t| t.id == id && t.state == TaskState::Todo);
        todo && wait_of(before, id) != Wait::Free
    };
    let free = |t: &&Task| t.state == TaskState::Todo && wait_of(after, t.id) == Wait::Free;
    let ids = after.tasks.iter().filter(free).map(|t| t.id);
    ids.filter(|id| was_blocked(*id)).collect()
}

/// The tasks that are not done and wait on `id`.
#[allow(dead_code)] // D2
pub fn dependents(store: &Store, id: TaskId) -> Vec<TaskId> {
    let waits = |t: &&Task| t.state != TaskState::Done && t.blocked_by.contains(&id);
    store.tasks.iter().filter(waits).map(|t| t.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with tasks `1..=n`, each `(state, blocked_by)`.
    fn store(spec: &[(TaskState, &[u32])]) -> Store {
        let mut store = Store::empty();
        for (n, (state, blockers)) in spec.iter().enumerate() {
            let id = u32::try_from(n + 1).unwrap();
            let mut task = Task::new(TaskId(id), "t", 0).unwrap();
            task.state = *state;
            task.blocked_by = blockers.iter().map(|b| TaskId(*b)).collect();
            store.tasks.push(task);
        }
        store.next_id = u32::try_from(spec.len() + 1).unwrap();
        store
    }

    use TaskState::{Doing, Done, Todo};

    fn blocker(id: u32, mark: Option<Mark>) -> Blocker {
        Blocker {
            id: TaskId(id),
            mark,
        }
    }

    #[test]
    fn would_cycle_self() {
        let s = store(&[(Todo, &[])]);
        assert!(would_cycle(&s, TaskId(1), TaskId(1)));
    }

    #[test]
    fn would_cycle_two() {
        let s = store(&[(Todo, &[]), (Todo, &[1])]);
        assert!(would_cycle(&s, TaskId(1), TaskId(2)));
        assert!(!would_cycle(&s, TaskId(2), TaskId(1)));
    }

    #[test]
    fn would_cycle_long_chain() {
        let s = store(&[(Todo, &[]), (Todo, &[1]), (Todo, &[2])]);
        assert!(would_cycle(&s, TaskId(1), TaskId(3)));
        assert!(!would_cycle(&s, TaskId(3), TaskId(1)));
    }

    #[test]
    fn diamond_is_not_a_cycle() {
        let s = store(&[(Todo, &[]), (Todo, &[1]), (Todo, &[1]), (Todo, &[2])]);
        assert!(!would_cycle(&s, TaskId(4), TaskId(3)));
    }

    #[test]
    fn would_cycle_dangling_leaf() {
        let s = store(&[(Todo, &[9]), (Todo, &[])]);
        assert!(!would_cycle(&s, TaskId(2), TaskId(1)));
        assert!(!would_cycle(&s, TaskId(2), TaskId(9)));
    }

    #[test]
    fn hand_edited_cycle_is_wait_cycle_no_panic() {
        let s = store(&[
            (Todo, &[1]),
            (Todo, &[3]),
            (Todo, &[4]),
            (Todo, &[2]),
            (Todo, &[2]),
            (Todo, &[]),
        ]);
        for id in [1, 2, 3, 4] {
            assert!(on_cycle(&s, TaskId(id)), "{id}");
            assert_eq!(wait_of(&s, TaskId(id)), Wait::Cycle, "{id}");
        }
        assert_eq!(wait_of(&s, TaskId(5)), Wait::Cycle);
        assert!(!on_cycle(&s, TaskId(5)));
        assert_eq!(wait_of(&s, TaskId(6)), Wait::Free);
        assert!(unblocked(&s, &s).is_empty());
    }

    #[test]
    fn wait_free_when_blockers_done() {
        let s = store(&[(Done, &[]), (Done, &[]), (Todo, &[1, 2]), (Todo, &[])]);
        assert_eq!(wait_of(&s, TaskId(3)), Wait::Free);
        assert_eq!(wait_of(&s, TaskId(4)), Wait::Free);
    }

    #[test]
    fn wait_waiting_lists_blockers() {
        let s = store(&[(Doing, &[]), (Done, &[]), (Todo, &[1, 2, 5]), (Todo, &[1])]);
        assert_eq!(
            wait_of(&s, TaskId(3)),
            Wait::Waiting(vec![blocker(1, None), blocker(5, Some(Mark::Deleted))])
        );
        assert_eq!(
            wait_of(&s, TaskId(4)),
            Wait::Waiting(vec![blocker(1, None)])
        );
    }

    #[test]
    fn wait_marks_deleted() {
        let s = store(&[(Todo, &[7])]);
        assert_eq!(
            wait_of(&s, TaskId(1)),
            Wait::Waiting(vec![blocker(7, Some(Mark::Deleted))])
        );
    }

    #[test]
    fn wait_marks_closed() {
        let mut s = store(&[(Doing, &[]), (Todo, &[1])]);
        s.tasks[0]
            .extra
            .insert("pr_seen".to_owned(), "closed".into());
        assert_eq!(
            wait_of(&s, TaskId(2)),
            Wait::Waiting(vec![blocker(1, Some(Mark::Closed))])
        );
        s.tasks[0].state = Done;
        assert_eq!(wait_of(&s, TaskId(2)), Wait::Free);
    }

    #[test]
    fn doing_task_not_blocked() {
        let s = store(&[(Todo, &[]), (Doing, &[1]), (Done, &[1])]);
        assert_eq!(wait_of(&s, TaskId(2)), Wait::Free);
        assert_eq!(wait_of(&s, TaskId(3)), Wait::Free);
    }

    #[test]
    fn unblocked_on_move_to_done() {
        let before = store(&[
            (Doing, &[]),
            (Todo, &[1]),
            (Todo, &[1, 4]),
            (Todo, &[]),
            (Doing, &[1]),
        ]);
        let mut after = before.clone();
        after.tasks[0].state = Done;
        assert_eq!(unblocked(&before, &after), [TaskId(2)]);
    }

    #[test]
    fn unblocked_on_edge_removed() {
        let before = store(&[(Doing, &[]), (Todo, &[1])]);
        let mut after = before.clone();
        after.tasks[1].blocked_by.clear();
        assert_eq!(unblocked(&before, &after), [TaskId(2)]);
        assert!(unblocked(&after, &before).is_empty());
    }

    #[test]
    fn deleted_blocker_does_not_unblock() {
        let before = store(&[(Doing, &[]), (Todo, &[1])]);
        let mut after = before.clone();
        after.tasks.remove(0);
        assert!(unblocked(&before, &after).is_empty());
    }

    #[test]
    fn dependents_are_the_tasks_not_done_that_wait() {
        let s = store(&[
            (Doing, &[]),
            (Todo, &[1]),
            (Done, &[1]),
            (Doing, &[1, 2]),
            (Todo, &[2]),
        ]);
        assert_eq!(dependents(&s, TaskId(1)), [TaskId(2), TaskId(4)]);
        assert_eq!(dependents(&s, TaskId(2)), [TaskId(4), TaskId(5)]);
        assert!(dependents(&s, TaskId(5)).is_empty());
    }
}
