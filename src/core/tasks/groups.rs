//! Which tasks go together on the board: pure, no IO. Two tasks are in one
//! group when pending dependencies join them, directly or through others; the
//! agents of one task are a group by themselves.

use std::collections::{HashMap, HashSet};

use super::{TaskId, TaskState, store::Store, tiles::Tile};

/// The group of each task that has one, named by its lowest task id.
pub struct Groups {
    of: HashMap<TaskId, TaskId>,
}

impl Groups {
    pub fn new(store: &Store, tiles: &[Tile]) -> Groups {
        let at: HashMap<TaskId, usize> = (store.tasks.iter().enumerate())
            .rev()
            .map(|(n, t)| (t.id, n))
            .collect();
        let pending = |n: usize| store.tasks[n].state != TaskState::Done;
        let mut root: Vec<usize> = (0..store.tasks.len()).collect();
        for (n, task) in store.tasks.iter().enumerate().filter(|(n, _)| pending(*n)) {
            for blocker in task.blocked_by.iter().filter_map(|b| at.get(b)) {
                if pending(*blocker) {
                    let (a, b) = (find(&mut root, n), find(&mut root, *blocker));
                    root[a.max(b)] = a.min(b);
                }
            }
        }
        let mut size = vec![0usize; root.len()];
        for n in (0..root.len()).filter(|n| pending(*n)) {
            size[find(&mut root, n)] += 1;
        }
        let mut agents: HashMap<TaskId, usize> = HashMap::new();
        for task in tiles.iter().filter_map(|t| t.task) {
            *agents.entry(task).or_default() += 1;
        }
        let mut lowest: HashMap<usize, TaskId> = HashMap::new();
        for (n, task) in store.tasks.iter().enumerate() {
            let low = lowest.entry(find(&mut root, n)).or_insert(task.id);
            *low = (*low).min(task.id);
        }
        let mut of = HashMap::new();
        for (n, task) in store.tasks.iter().enumerate() {
            let top = find(&mut root, n);
            let joined = pending(n) && size[top] > 1;
            if joined || agents.get(&task.id).is_some_and(|c| *c > 1) {
                of.insert(task.id, lowest[&top]);
            }
        }
        Groups { of }
    }

    /// The group `task` is in, if it is in one.
    pub fn of(&self, task: TaskId) -> Option<TaskId> {
        self.of.get(&task).copied()
    }

    /// The group ids, lowest first.
    pub fn ids(&self) -> Vec<TaskId> {
        let ids: HashSet<TaskId> = self.of.values().copied().collect();
        let mut ids: Vec<TaskId> = ids.into_iter().collect();
        ids.sort();
        ids
    }

    /// A slot among `slots` for each group: its id modulo `slots`, or the next
    /// free one when a lower group has it. With more groups than slots the
    /// slots repeat.
    pub fn slots(&self, slots: usize) -> HashMap<TaskId, usize> {
        let mut taken = vec![false; slots];
        let mut out = HashMap::new();
        for id in self.ids().into_iter().filter(|_| slots > 0) {
            let want = usize::try_from(id.0).unwrap_or(0) % slots;
            let slot = (0..slots)
                .map(|k| (want + k) % slots)
                .find(|s| !taken[*s])
                .unwrap_or(want);
            taken[slot] = true;
            out.insert(id, slot);
        }
        out
    }
}

/// The root of `n`, with the path halved.
fn find(root: &mut [usize], mut n: usize) -> usize {
    while root[n] != n {
        root[n] = root[root[n]];
        n = root[n];
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        ai::agents::AgentKey,
        layout::PaneId,
        tasks::{Task, tiles::Chip},
    };

    /// Tasks 1..=n in `states`, with `(task, blocker)` edges.
    fn store(states: &[TaskState], edges: &[(u32, u32)]) -> Store {
        let mut store = Store::empty();
        for (n, state) in states.iter().enumerate() {
            let id = TaskId(u32::try_from(n + 1).unwrap());
            let mut task = Task::new(id, "t", 1).unwrap();
            task.state = *state;
            store.tasks.push(task);
        }
        for (task, blocker) in edges {
            let at = usize::try_from(task - 1).unwrap();
            store.tasks[at].blocked_by.push(TaskId(*blocker));
        }
        store
    }

    fn todo(n: usize) -> Vec<TaskState> {
        vec![TaskState::Todo; n]
    }

    fn agent(pane: u32, task: Option<u32>) -> Tile {
        Tile {
            key: AgentKey::Chat(PaneId::for_test(pane)),
            chip: Chip::Running,
            name: Default::default(),
            place: String::new(),
            usage: Default::default(),
            tools: None,
            using: None,
            status: String::new(),
            task: task.map(TaskId),
            term: None,
            hand: false,
            ask: None,
            loadout: None,
            lit: false,
            unseen: false,
        }
    }

    fn of(groups: &Groups, task: u32) -> Option<u32> {
        groups.of(TaskId(task)).map(|id| id.0)
    }

    #[test]
    fn a_direct_dependency_joins_two_tasks() {
        let g = Groups::new(&store(&todo(3), &[(2, 1)]), &[]);
        assert_eq!((of(&g, 1), of(&g, 2)), (Some(1), Some(1)));
        assert_eq!(of(&g, 3), None);
    }

    #[test]
    fn a_dependency_through_another_task_joins_them() {
        let g = Groups::new(&store(&todo(3), &[(2, 1), (3, 2)]), &[]);
        assert_eq!(
            (of(&g, 1), of(&g, 2), of(&g, 3)),
            (Some(1), Some(1), Some(1))
        );
    }

    #[test]
    fn two_tasks_on_one_pending_blocker_share_its_group() {
        let g = Groups::new(&store(&todo(3), &[(2, 1), (3, 1)]), &[]);
        assert_eq!(
            (of(&g, 1), of(&g, 2), of(&g, 3)),
            (Some(1), Some(1), Some(1))
        );
    }

    #[test]
    fn a_done_blocker_splits_the_group() {
        let mut states = todo(3);
        states[0] = TaskState::Done;
        let g = Groups::new(&store(&states, &[(2, 1), (3, 1)]), &[]);
        assert_eq!((of(&g, 1), of(&g, 2), of(&g, 3)), (None, None, None));
    }

    #[test]
    fn a_done_task_with_agents_joins_nothing_else() {
        let mut states = todo(3);
        states[0] = TaskState::Done;
        let tiles = [agent(1, Some(1))];
        let g = Groups::new(&store(&states, &[(2, 1), (3, 1)]), &tiles);
        assert_eq!((of(&g, 1), of(&g, 2), of(&g, 3)), (None, None, None));
    }

    #[test]
    fn two_agents_on_one_task_make_a_group() {
        let tiles = [agent(1, Some(2)), agent(2, Some(2)), agent(3, Some(3))];
        let g = Groups::new(&store(&todo(3), &[]), &tiles);
        assert_eq!((of(&g, 1), of(&g, 2), of(&g, 3)), (None, Some(2), None));
    }

    #[test]
    fn unrelated_agents_and_chats_with_no_task_have_no_group() {
        let tiles = [agent(1, Some(1)), agent(2, Some(2)), agent(3, None)];
        let g = Groups::new(&store(&todo(2), &[]), &tiles);
        assert_eq!((of(&g, 1), of(&g, 2)), (None, None));
        assert!(g.ids().is_empty());
    }

    #[test]
    fn agents_of_a_task_the_store_lacks_make_no_group() {
        let tiles = [agent(1, Some(9)), agent(2, Some(9))];
        let g = Groups::new(&store(&todo(2), &[]), &tiles);
        assert!(g.ids().is_empty());
    }

    #[test]
    fn a_cycle_is_one_group_and_terminates() {
        let g = Groups::new(&store(&todo(3), &[(1, 2), (2, 1), (3, 3)]), &[]);
        assert_eq!((of(&g, 1), of(&g, 2)), (Some(1), Some(1)));
        assert_eq!(of(&g, 3), None);
    }

    #[test]
    fn a_deleted_blocker_joins_nothing() {
        let g = Groups::new(&store(&todo(2), &[(2, 7)]), &[]);
        assert_eq!((of(&g, 1), of(&g, 2)), (None, None));
    }

    #[test]
    fn the_group_is_named_by_its_lowest_id_whatever_the_order() {
        let mut s = store(&todo(3), &[(1, 3), (2, 3)]);
        s.tasks.reverse();
        let g = Groups::new(&s, &[]);
        assert_eq!(g.ids(), vec![TaskId(1)]);
        assert_eq!(of(&g, 3), Some(1));
    }

    #[test]
    fn the_group_ignores_the_agents_states_and_order() {
        let s = store(&todo(2), &[(2, 1)]);
        let mut tiles = [agent(1, Some(1)), agent(2, Some(2))];
        let before = Groups::new(&s, &tiles).of(TaskId(2));
        tiles[0].chip = Chip::Failed;
        tiles.reverse();
        assert_eq!(Groups::new(&s, &tiles).of(TaskId(2)), before);
    }

    #[test]
    fn groups_shown_together_get_different_slots_while_slots_remain() {
        let s = store(&todo(10), &[(2, 1), (4, 3), (6, 5), (8, 7), (10, 9)]);
        let g = Groups::new(&s, &[]);
        let slots = g.slots(5);
        let used: HashSet<usize> = slots.values().copied().collect();
        assert_eq!(slots.len(), 5);
        assert_eq!(used.len(), 5);
        // 1 and 6 want the same slot: the later one moves on.
        let few = Groups::new(&store(&todo(6), &[(2, 1), (6, 5)]), &[]).slots(4);
        assert_eq!(few[&TaskId(1)], 1);
        assert_eq!(few[&TaskId(5)], 2);
    }

    #[test]
    fn a_slot_does_not_depend_on_the_other_groups_when_they_do_not_collide() {
        let one = Groups::new(&store(&todo(4), &[(4, 3)]), &[]).slots(5);
        let two = Groups::new(&store(&todo(4), &[(2, 1), (4, 3)]), &[]).slots(5);
        assert_eq!(one[&TaskId(3)], two[&TaskId(3)]);
    }

    #[test]
    fn more_groups_than_slots_repeat_slots_and_never_panic() {
        let s = store(&todo(8), &[(2, 1), (4, 3), (6, 5), (8, 7)]);
        let slots = Groups::new(&s, &[]).slots(2);
        assert_eq!(slots.len(), 4);
        assert!(slots.values().all(|n| *n < 2));
        assert!(Groups::new(&s, &[]).slots(0).is_empty());
    }
}
