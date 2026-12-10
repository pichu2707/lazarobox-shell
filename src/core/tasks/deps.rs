//! The dependency graph of the board: pure, no IO. An edge is one `blocked_by`
//! entry; "blocked" is derived from the tasks, never stored.

use std::{cell::OnceCell, collections::HashMap};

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

/// The tasks of a store indexed by id, to read the graph in one pass: a walk
/// costs the tasks and edges it meets, never a scan of the store per task.
pub struct Graph<'a> {
    tasks: &'a [Task],
    at: HashMap<TaskId, usize>,
    /// Which tasks are on a cycle, found once on first use.
    cyclic: OnceCell<Vec<bool>>,
}

impl<'a> Graph<'a> {
    pub fn new(store: &'a Store) -> Graph<'a> {
        let at = (store.tasks.iter().enumerate())
            .map(|(n, t)| (t.id, n))
            .collect();
        Graph {
            tasks: &store.tasks,
            at,
            cyclic: OnceCell::new(),
        }
    }

    fn task(&self, id: TaskId) -> Option<&'a Task> {
        self.at.get(&id).map(|n| &self.tasks[*n])
    }

    /// Whether `task` waiting on `blocker` would close a cycle (a self-edge
    /// too). Every edge counts, a done blocker's too: the refusal is
    /// structural, so reopening a task can never leave a cycle behind.
    pub fn would_cycle(&self, task: TaskId, blocker: TaskId) -> bool {
        let mut seen = vec![false; self.tasks.len()];
        let mut todo = vec![blocker];
        while let Some(id) = todo.pop() {
            if id == task {
                return true;
            }
            // An id that no longer exists is a leaf.
            let Some(n) = self.at.get(&id) else { continue };
            if !std::mem::replace(&mut seen[*n], true) {
                todo.extend(self.tasks[*n].blocked_by.iter().copied());
            }
        }
        false
    }

    /// Whether `id` is on a cycle of edges whose blocker is not done: a done
    /// blocker does not block, so it cannot hold a task in a cycle.
    pub fn on_cycle(&self, id: TaskId) -> bool {
        let cyclic = self.cyclic.get_or_init(|| self.cycles());
        self.at.get(&id).is_some_and(|n| cyclic[*n])
    }

    /// Tarjan's strongly connected components, without recursion: a task is
    /// on a cycle when its component holds another task or it waits on itself.
    fn cycles(&self) -> Vec<bool> {
        let open = |t: &Task| {
            let edges = t.blocked_by.iter().filter_map(|b| self.at.get(b).copied());
            edges
                .filter(|j| self.tasks[*j].state != TaskState::Done)
                .collect::<Vec<usize>>()
        };
        let next_of: Vec<Vec<usize>> = self.tasks.iter().map(open).collect();
        let n = self.tasks.len();
        let (mut order, mut low) = (vec![usize::MAX; n], vec![0; n]);
        let (mut on_stack, mut found) = (vec![false; n], vec![false; n]);
        let (mut stack, mut count) = (Vec::new(), 0);
        for root in 0..n {
            if order[root] != usize::MAX {
                continue;
            }
            let mut calls = vec![(root, 0)];
            (order[root], low[root], count) = (count, count, count + 1);
            stack.push(root);
            on_stack[root] = true;
            while let Some(&(v, i)) = calls.last() {
                if let Some(&w) = next_of[v].get(i) {
                    if let Some(top) = calls.last_mut() {
                        top.1 += 1;
                    }
                    if order[w] == usize::MAX {
                        (order[w], low[w], count) = (count, count, count + 1);
                        stack.push(w);
                        on_stack[w] = true;
                        calls.push((w, 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(order[w]);
                    }
                    continue;
                }
                calls.pop();
                if let Some(&(parent, _)) = calls.last() {
                    low[parent] = low[parent].min(low[v]);
                }
                if low[v] == order[v] {
                    let from = stack.iter().rposition(|x| *x == v).unwrap_or(0);
                    let part: Vec<usize> = stack.drain(from..).collect();
                    let loops = part.len() > 1 || next_of[v].contains(&v);
                    for x in part {
                        on_stack[x] = false;
                        found[x] = loops;
                    }
                }
            }
        }
        found
    }

    /// What `id` waits on: only a `Todo` task waits, and only on blockers that
    /// are not `Done`. A missing task is a deleted blocker.
    pub fn wait_of(&self, id: TaskId) -> Wait {
        let Some(task) = self.task(id).filter(|t| t.state == TaskState::Todo) else {
            return Wait::Free;
        };
        let mut open = Vec::new();
        for blocker in &task.blocked_by {
            let mark = match self.task(*blocker) {
                None => Some(Mark::Deleted),
                Some(t) if t.state == TaskState::Done => continue,
                Some(t) => (pr_seen(t) == Some(PrState::Closed)).then_some(Mark::Closed),
            };
            open.push(Blocker { id: *blocker, mark });
        }
        if open.is_empty() {
            Wait::Free
        } else if self.on_cycle(id) || open.iter().all(|b| self.on_cycle(b.id)) {
            Wait::Cycle
        } else {
            Wait::Waiting(open)
        }
    }
}

/// [`Graph::would_cycle`] on a store read once.
pub fn would_cycle(store: &Store, task: TaskId, blocker: TaskId) -> bool {
    Graph::new(store).would_cycle(task, blocker)
}

/// [`Graph::on_cycle`] on a store read once.
pub fn on_cycle(store: &Store, id: TaskId) -> bool {
    Graph::new(store).on_cycle(id)
}

/// [`Graph::wait_of`] on a store read once; a screen that asks for many tasks
/// builds one [`Graph`] instead.
pub fn wait_of(store: &Store, id: TaskId) -> Wait {
    Graph::new(store).wait_of(id)
}

/// The tasks blocked in `before` that are `Todo` and free in `after`.
pub fn unblocked(before: &Store, after: &Store) -> Vec<TaskId> {
    let (was, now) = (Graph::new(before), Graph::new(after));
    let was_blocked = |id: TaskId| {
        let todo = was.task(id).is_some_and(|t| t.state == TaskState::Todo);
        todo && was.wait_of(id) != Wait::Free
    };
    let free = |t: &&Task| t.state == TaskState::Todo && now.wait_of(t.id) == Wait::Free;
    let ids = after.tasks.iter().filter(free).map(|t| t.id);
    ids.filter(|id| was_blocked(*id)).collect()
}

/// The tasks that are not done and wait on `id`.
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
    use TaskState::Review;

    #[test]
    fn review_task_is_not_blocked() {
        let s = store(&[(Todo, &[]), (Review, &[1])]);
        assert_eq!(wait_of(&s, TaskId(2)), Wait::Free);
    }

    #[test]
    fn reopened_blocker_blocks_again() {
        let before = store(&[(Done, &[]), (Todo, &[1])]);
        assert_eq!(wait_of(&before, TaskId(2)), Wait::Free);
        let mut after = before.clone();
        after.tasks[0].state = Review;
        assert_eq!(
            wait_of(&after, TaskId(2)),
            Wait::Waiting(vec![blocker(1, None)])
        );
        assert!(unblocked(&after, &before) == [TaskId(2)]);
        assert!(unblocked(&before, &after).is_empty());
    }

    #[test]
    fn a_done_blocker_does_not_make_a_cycle() {
        let s = store(&[(Todo, &[2, 3]), (Done, &[1]), (Doing, &[])]);
        assert!(!on_cycle(&s, TaskId(1)));
        assert_eq!(
            wait_of(&s, TaskId(1)),
            Wait::Waiting(vec![blocker(3, None)])
        );
        let mut open = s.clone();
        open.tasks[1].state = Doing;
        assert!(on_cycle(&open, TaskId(1)));
        assert_eq!(wait_of(&open, TaskId(1)), Wait::Cycle);
    }

    #[test]
    fn a_long_chain_is_walked_once() {
        let spec: Vec<(TaskState, Vec<u32>)> = (1..=1000u32)
            .map(|n| (Todo, if n == 1 { vec![] } else { vec![n - 1] }))
            .collect();
        let spec: Vec<(TaskState, &[u32])> = spec.iter().map(|(s, b)| (*s, b.as_slice())).collect();
        let s = store(&spec);
        assert!(would_cycle(&s, TaskId(1), TaskId(1000)));
        assert!(!would_cycle(&s, TaskId(1000), TaskId(1)));
        assert_eq!(
            wait_of(&s, TaskId(1000)),
            Wait::Waiting(vec![blocker(999, None)])
        );
        assert!(unblocked(&s, &s).is_empty());
    }

    #[test]
    fn unblocked_names_only_tasks_that_were_blocked_and_are_free_todo() {
        let before = store(&[(Doing, &[]), (Todo, &[1]), (Todo, &[1]), (Todo, &[1])]);
        let mut after = before.clone();
        after.tasks[0].state = Done;
        after.tasks[1].state = Doing;
        after.tasks.remove(2);
        let mut added = Task::new(TaskId(9), "new", 0).unwrap();
        added.blocked_by = vec![TaskId(1)];
        after.tasks.push(added);
        assert_eq!(unblocked(&before, &after), [TaskId(4)]);
    }

    #[test]
    fn an_edge_removed_from_a_cycle_unblocks() {
        let before = store(&[(Todo, &[2]), (Todo, &[1])]);
        let mut after = before.clone();
        after.tasks[0].blocked_by.clear();
        assert_eq!(wait_of(&before, TaskId(1)), Wait::Cycle);
        assert_eq!(unblocked(&before, &after), [TaskId(1)]);
    }
}
