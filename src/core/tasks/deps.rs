//! The dependency graph of the board: pure, no IO. An edge is one `blocked_by`
//! entry; "blocked" is derived from the tasks, never stored.

use std::{cell::OnceCell, collections::HashMap};

use super::{
    Task, TaskId, TaskState,
    merge::{PrState, pr_seen},
    store::Store,
    tiles,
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
    fn on_cycle(&self, id: TaskId) -> bool {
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
#[cfg(test)]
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

/// The tasks `after` frees because a blocker of theirs reached `done`; a task
/// freed by dropping an edge, or by a blocker deleted, is not named.
pub fn freed_by_done(before: &Store, after: &Store) -> Vec<TaskId> {
    let was_open = |id: TaskId| {
        before
            .tasks
            .iter()
            .any(|t| t.id == id && t.state != TaskState::Done)
    };
    let finished: Vec<TaskId> = (after.tasks.iter())
        .filter(|t| t.state == TaskState::Done && was_open(t.id))
        .map(|t| t.id)
        .collect();
    let waits = |id: &TaskId| {
        let task = after.tasks.iter().find(|t| t.id == *id);
        task.is_some_and(|t| t.blocked_by.iter().any(|b| finished.contains(b)))
    };
    unblocked(before, after).into_iter().filter(waits).collect()
}

/// The tasks that wait because of `id`: blocked now, with `id` among their
/// edges. Nobody waits on a task that is done.
pub fn dependents(store: &Store, id: TaskId) -> Vec<TaskId> {
    let graph = Graph::new(store);
    if graph.task(id).is_some_and(|t| t.state == TaskState::Done) {
        return Vec::new();
    }
    let waits = |t: &&Task| t.blocked_by.contains(&id) && graph.wait_of(t.id) != Wait::Free;
    store.tasks.iter().filter(waits).map(|t| t.id).collect()
}

/// Why an edge cannot be added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    SelfEdge,
    Duplicate,
    Cycle,
}

impl Edge {
    /// The notice for the refusal of `task` waiting on `blocker`: ids only.
    pub fn line(self, task: TaskId, blocker: TaskId) -> String {
        match self {
            Self::SelfEdge => "tasks: a task cannot wait on itself".to_owned(),
            Self::Duplicate => format!("tasks: #{} is already a blocker of #{}", blocker.0, task.0),
            Self::Cycle => format!(
                "tasks: #{} already depends on #{} (through other tasks); that would be a cycle",
                blocker.0, task.0
            ),
        }
    }
}

/// Whether `task` may wait on `blocker`.
pub fn check_edge(store: &Store, task: TaskId, blocker: TaskId) -> Result<(), Edge> {
    let waits = store
        .tasks
        .iter()
        .any(|t| t.id == task && t.blocked_by.contains(&blocker));
    if task == blocker {
        Err(Edge::SelfEdge)
    } else if waits {
        Err(Edge::Duplicate)
    } else if would_cycle(store, task, blocker) {
        Err(Edge::Cycle)
    } else {
        Ok(())
    }
}

/// One row of the picker: a task, or an edge to a task that is gone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub id: TaskId,
    pub note: String,
}

/// The rows of the picker of `id`: every task in column order, then the
/// blockers that no longer exist.
pub fn items(store: &Store, id: TaskId) -> Vec<Item> {
    let row = |t: &Task| Item {
        id: t.id,
        note: if t.id == id {
            "this task"
        } else {
            t.state.label()
        }
        .to_owned(),
    };
    let mut rows: Vec<Item> = tiles::ordered(&store.tasks).into_iter().map(row).collect();
    let mine = store.tasks.iter().find(|t| t.id == id);
    for gone in mine.iter().flat_map(|t| &t.blocked_by) {
        if !store.tasks.iter().any(|t| t.id == *gone) {
            rows.push(Item {
                id: *gone,
                note: "deleted".to_owned(),
            });
        }
    }
    rows
}

/// `text` cut to `room` characters, with `…` where it was cut.
fn cut(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_owned();
    }
    let keep = room.saturating_sub(1);
    let head: String = text.chars().take(keep).collect();
    if room > 0 { head + "\u{2026}" } else { head }
}

/// The picker as one line of `width` columns: the rows around the cursor
/// `at`, which sits between brackets, the chosen ones marked with `x`.
pub fn picker_line(
    id: TaskId,
    items: &[Item],
    at: usize,
    chosen: &[TaskId],
    width: usize,
) -> String {
    let cells: Vec<String> = (items.iter().enumerate())
        .map(|(n, item)| {
            let note = match item.note.as_str() {
                note @ ("deleted" | "this task") => format!("({note})"),
                note => note.to_owned(),
            };
            let mark = if chosen.contains(&item.id) { "x " } else { "" };
            let cell = format!("{mark}#{} {note}", item.id.0);
            if n == at { format!("[{cell}]") } else { cell }
        })
        .collect();
    let head = format!("#{} waits on: ", id.0);
    let Some(last) = cells.len().checked_sub(1) else {
        return cut(&format!("{head}no other task"), width);
    };
    let at = at.min(last);
    let text = |lo: usize, hi: usize| {
        let left = if lo > 0 { "\u{2026} " } else { "" };
        let right = if hi < last { " \u{2026}" } else { "" };
        format!("{left}{}{right}", cells[lo..=hi].join(" \u{b7} "))
    };
    let size = |s: &str| s.chars().count();
    // The head goes first when the cursor would not fit with it.
    let head = if size(&head) + size(&text(at, at)) <= width {
        head
    } else {
        String::new()
    };
    let room = width.saturating_sub(size(&head));
    let (mut lo, mut hi) = (at, at);
    loop {
        if hi < last && size(&text(lo, hi + 1)) <= room {
            hi += 1;
        } else if lo > 0 && size(&text(lo - 1, hi)) <= room {
            lo -= 1;
        } else {
            break;
        }
    }
    cut(&(head + &text(lo, hi)), width)
}

/// The blockers as ids with their mark: `#5`, `#7 (deleted)`, `#9 (closed)`.
pub fn names(blockers: &[Blocker]) -> Vec<String> {
    (blockers.iter())
        .map(|b| match b.mark {
            None => format!("#{}", b.id.0),
            Some(Mark::Deleted) => format!("#{} (deleted)", b.id.0),
            Some(Mark::Closed) => format!("#{} (closed)", b.id.0),
        })
        .collect()
}

/// The column's line for a task that waits, cut to `width` columns.
pub fn waiting_text(wait: &Wait, width: usize) -> Option<String> {
    let blockers = match wait {
        Wait::Free => return None,
        Wait::Cycle => return Some(cut("  blocked \u{b7} cycle", width)),
        Wait::Waiting(blockers) => blockers,
    };
    let names = names(blockers);
    let fits = |text: &String| text.chars().count() <= width;
    let full = format!("  waiting on {}", names.join(", "));
    if fits(&full) {
        return Some(full);
    }
    for shown in (1..names.len()).rev() {
        let rest = names.len() - shown;
        let text = format!("  waiting on {}, +{rest}", names[..shown].join(", "));
        if fits(&text) {
            return Some(text);
        }
    }
    Some(cut(&format!("  waiting on {}", names.len()), width))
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
    fn dependents_are_the_todo_tasks_blocked_by_it() {
        let s = store(&[
            (Doing, &[]),
            (Todo, &[1]),
            (Done, &[1]),
            (Doing, &[1, 2]),
            (Todo, &[2]),
        ]);
        assert_eq!(dependents(&s, TaskId(1)), [TaskId(2)]);
        assert_eq!(dependents(&s, TaskId(2)), [TaskId(5)]);
        assert!(dependents(&s, TaskId(5)).is_empty());
        let done = store(&[(Done, &[]), (Todo, &[1])]);
        assert!(
            dependents(&done, TaskId(1)).is_empty(),
            "a done blocker blocks nobody"
        );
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

    #[test]
    fn check_edge_names_each_refusal() {
        let s = store(&[(Todo, &[]), (Todo, &[1]), (Todo, &[2]), (Todo, &[])]);
        assert_eq!(check_edge(&s, TaskId(2), TaskId(2)), Err(Edge::SelfEdge));
        assert_eq!(check_edge(&s, TaskId(2), TaskId(1)), Err(Edge::Duplicate));
        assert_eq!(check_edge(&s, TaskId(1), TaskId(3)), Err(Edge::Cycle));
        assert_eq!(check_edge(&s, TaskId(3), TaskId(4)), Ok(()));
        assert_eq!(check_edge(&s, TaskId(4), TaskId(1)), Ok(()));
    }

    #[test]
    fn edge_lines_are_distinct_and_hold_ids_only() {
        let lines = [
            Edge::SelfEdge.line(TaskId(7), TaskId(7)),
            Edge::Duplicate.line(TaskId(7), TaskId(5)),
            Edge::Cycle.line(TaskId(7), TaskId(5)),
        ];
        assert_eq!(lines[0], "tasks: a task cannot wait on itself");
        assert_eq!(lines[1], "tasks: #5 is already a blocker of #7");
        assert_eq!(
            lines[2],
            "tasks: #5 already depends on #7 (through other tasks); that would be a cycle"
        );
    }

    #[test]
    fn items_list_every_task_in_column_order_then_dangling_edges() {
        let s = store(&[(Done, &[]), (Todo, &[9, 1]), (Doing, &[])]);
        let listed = items(&s, TaskId(2));
        let rows: Vec<(u32, &str)> = listed.iter().map(|i| (i.id.0, i.note.as_str())).collect();
        assert_eq!(
            rows,
            [(3, "doing"), (2, "this task"), (1, "done"), (9, "deleted")]
        );
    }

    fn two_items() -> (Vec<Item>, Vec<TaskId>) {
        let item = |id, note: &str| Item {
            id: TaskId(id),
            note: note.to_owned(),
        };
        let items: Vec<Item> = vec![
            item(5, "todo"),
            item(6, "doing"),
            item(12, "review"),
            item(9, "deleted"),
        ];
        (items, vec![TaskId(5), TaskId(9)])
    }

    #[test]
    fn picker_line_marks_chosen_and_brackets_the_cursor() {
        let (items, chosen) = two_items();
        let line = picker_line(TaskId(7), &items, 0, &chosen, 120);
        assert_eq!(
            line,
            "#7 waits on: [x #5 todo] \u{b7} #6 doing \u{b7} #12 review \u{b7} x #9 (deleted)"
        );
        let line = picker_line(TaskId(7), &items, 1, &chosen, 120);
        assert!(
            line.contains("x #5 todo \u{b7} [#6 doing] \u{b7}"),
            "{line}"
        );
    }

    #[test]
    fn picker_line_keeps_the_cursor_in_view_at_24_40_80() {
        let (items, chosen) = two_items();
        for width in [24, 40, 80] {
            for at in 0..items.len() {
                let line = picker_line(TaskId(7), &items, at, &chosen, width);
                assert!(line.chars().count() <= width, "{width}/{at}: {line}");
                let id = items[at].id.0;
                assert!(line.contains(&format!("#{id} ")), "{width}/{at}: {line}");
                assert!(line.contains('['), "{width}/{at}: {line}");
            }
        }
    }

    #[test]
    fn waiting_text_full_and_cycle() {
        let w = Wait::Waiting(vec![
            blocker(5, None),
            blocker(7, Some(Mark::Deleted)),
            blocker(9, Some(Mark::Closed)),
        ]);
        assert_eq!(
            waiting_text(&w, 80).as_deref(),
            Some("  waiting on #5, #7 (deleted), #9 (closed)")
        );
        assert_eq!(
            waiting_text(&Wait::Cycle, 80).as_deref(),
            Some("  blocked \u{b7} cycle")
        );
        assert_eq!(waiting_text(&Wait::Free, 80), None);
    }

    #[test]
    fn waiting_text_falls_back_when_narrow() {
        let w = Wait::Waiting(vec![blocker(5, None), blocker(7, None), blocker(9, None)]);
        assert_eq!(waiting_text(&w, 20).as_deref(), Some("  waiting on #5, +2"));
        assert_eq!(waiting_text(&w, 16).as_deref(), Some("  waiting on 3"));
        let cut = waiting_text(&w, 8).unwrap();
        assert!(
            cut.chars().count() <= 8 && cut.ends_with('\u{2026}'),
            "{cut}"
        );
        assert_eq!(waiting_text(&w, 0).as_deref(), Some(""));
    }

    #[test]
    fn freed_by_done_names_a_blocker_that_reached_done() {
        let before = store(&[(Doing, &[]), (Todo, &[1]), (Todo, &[1, 4]), (Doing, &[])]);
        let mut after = before.clone();
        after.tasks[0].state = Done;
        assert_eq!(freed_by_done(&before, &after), [TaskId(2)]);
        after.tasks[3].state = Done;
        assert_eq!(freed_by_done(&before, &after), [TaskId(2), TaskId(3)]);
    }

    #[test]
    fn freed_by_done_ignores_an_edge_dropped_or_a_blocker_deleted() {
        let before = store(&[(Done, &[]), (Doing, &[]), (Todo, &[1, 2]), (Todo, &[2])]);
        let mut after = before.clone();
        after.tasks[2].blocked_by = vec![TaskId(1)];
        assert_eq!(unblocked(&before, &after), [TaskId(3)]);
        assert!(freed_by_done(&before, &after).is_empty());
        let mut gone = before.clone();
        gone.tasks.remove(1);
        gone.tasks[2].blocked_by.clear();
        assert!(freed_by_done(&before, &gone).is_empty());
    }
}
