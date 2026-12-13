//! The dependency picker of the board (task-deps D2): `b` opens it for the
//! selected task, Space toggles a blocker, Enter saves the choice once.
//! Every refusal is a notice, and a held key never decides.

use super::*;
use crate::core::tasks::BLOCKERS_MAX;

const KEYS: &str = "tasks: Space toggles, Enter saves, Esc cancels";
pub(super) const NO_OTHER: &str = "tasks: no other task to wait on";
const CAP: &str = "tasks: a task waits on at most 32 tasks";
const UNCHANGED: &str = "tasks: dependencies unchanged";

/// The picker of task `task`: its cursor on the first row that is another
/// task, and its blockers chosen.
pub(super) fn open(store: &Store, task: &Task) -> Mode {
    let rows = graph::items(store, task.id);
    let first = rows.iter().position(|row| row.id != task.id);
    Mode::Deps(task.id, first.unwrap_or(0), task.blocked_by.clone())
}

impl App {
    pub(super) fn on_deps_key(
        &mut self,
        (id, at, chosen): (TaskId, usize, Vec<TaskId>),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        let plain = key.modifiers == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        let last = self.deps_rows(id).saturating_sub(1);
        match key.code {
            _ if ctrl_c => Vec::new(),
            KeyCode::Esc if plain => Vec::new(),
            KeyCode::Up | KeyCode::Char('k') if plain => {
                self.keep(Mode::Deps(id, at.saturating_sub(1), chosen))
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                self.keep(Mode::Deps(id, (at + 1).min(last), chosen))
            }
            KeyCode::Char(' ') | KeyCode::Enter if plain && held => {
                self.keep(Mode::Deps(id, at, chosen))
            }
            KeyCode::Char(' ') if plain => self.toggle(id, at, chosen),
            KeyCode::Enter if plain => self.save_deps(id, at, chosen),
            _ => {
                self.notice = (!held).then(|| KEYS.to_owned());
                self.keep(Mode::Deps(id, at, chosen))
            }
        }
    }

    /// How many rows the picker of `id` lists.
    fn deps_rows(&self, id: TaskId) -> usize {
        let store = self.tasks.as_ref().and_then(Board::store);
        store.map_or(0, |store| graph::items(store, id).len())
    }

    /// The blockers `id` has on the board as it is now.
    fn blockers_now(&self, id: TaskId) -> Option<&Vec<TaskId>> {
        let store = self.tasks.as_ref()?.store()?;
        store
            .tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| &t.blocked_by)
    }

    /// The refusal of `blocker` as one more blocker of `id`, if any: a task
    /// that already waits on it stays allowed (it was only toggled off).
    fn edge_refusal(&self, id: TaskId, blocker: TaskId) -> Option<String> {
        let store = self.tasks.as_ref()?.store()?;
        if self.blockers_now(id)?.contains(&blocker) {
            return None;
        }
        let refused = graph::check_edge(store, id, blocker).err();
        refused.map(|why| why.line(id, blocker))
    }

    /// Space on the row `at`: adds or drops the blocker in the choice.
    fn toggle(&mut self, id: TaskId, at: usize, mut chosen: Vec<TaskId>) -> Vec<Effect> {
        let rows = self.tasks.as_ref().and_then(Board::store);
        let rows = rows
            .map(|store| graph::items(store, id))
            .unwrap_or_default();
        if let Some(blocker) = rows.get(at).map(|row| row.id) {
            if let Some(n) = chosen.iter().position(|b| *b == blocker) {
                chosen.remove(n);
            } else if chosen.len() >= BLOCKERS_MAX {
                self.notice = Some(CAP.to_owned());
            } else if let Some(line) = self.edge_refusal(id, blocker) {
                self.notice = Some(line);
            } else {
                chosen.push(blocker);
            }
        }
        self.keep(Mode::Deps(id, at, chosen))
    }

    /// Enter: checks every new edge again on the board as it is now, then
    /// saves the choice at once.
    fn save_deps(&mut self, id: TaskId, at: usize, chosen: Vec<TaskId>) -> Vec<Effect> {
        if self.tasks.as_ref().is_some_and(|b| b.saving) {
            self.notice = Some(SAVING.to_owned());
            return self.keep(Mode::Deps(id, at, chosen));
        }
        let refusal = chosen.iter().find_map(|b| self.edge_refusal(id, *b));
        if let Some(line) = refusal {
            self.notice = Some(line);
            return self.keep(Mode::Deps(id, at, chosen));
        }
        let (mut now, mut next) = (
            self.blockers_now(id).cloned().unwrap_or_default(),
            chosen.clone(),
        );
        now.sort_unstable();
        next.sort_unstable();
        if now == next {
            self.notice = Some(UNCHANGED.to_owned());
            return Vec::new();
        }
        let names: Vec<String> = chosen.iter().map(|b| format!("#{}", b.0)).collect();
        let list = if names.is_empty() {
            "no task".to_owned()
        } else {
            names.join(", ")
        };
        self.notice = Some(format!("tasks: #{} now waits on {list}", id.0));
        self.change(id, move |task| {
            task.blocked_by = chosen;
            Ok(())
        })
    }
}
