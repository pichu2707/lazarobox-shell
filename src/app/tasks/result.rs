//! The result of a task on the board (task-deps D3): its facts are read from
//! git once the task is done, `v` shows them as counts, `u` reads them again
//! and `e` edits the note. Result text is data: it is never in a notice.

use super::{merge::probe_of, *};
use crate::core::tasks::{
    launch::Probe,
    result::{ResultFacts, TaskResult, clean_note},
};

const KEYS: &str = "tasks: u reads git again, e edits the note, Esc closes";
const NOTE_SAME: &str = "tasks: result note unchanged";
const NOTE_CUT: &str = "tasks: result note cut to 500 characters";

/// The tasks that reached done between two stores and have a branch to read.
pub(super) fn newly_done(before: &Store, after: &Store) -> Vec<TaskId> {
    let was = |id| before.tasks.iter().find(|t| t.id == id);
    let fresh = |t: &&Task| t.state == TaskState::Done && t.branch.is_some();
    let moved = |t: &&Task| was(t.id).is_some_and(|b| b.state != TaskState::Done);
    (after.tasks.iter().filter(fresh).filter(moved))
        .map(|t| t.id)
        .collect()
}

/// `#1`, `#2`: ids only.
fn names(ids: &[TaskId]) -> String {
    let ids: Vec<String> = ids.iter().map(|id| format!("#{}", id.0)).collect();
    ids.join(", ")
}

impl Board {
    /// Whether the facts of `id` are being read.
    pub(super) fn is_reading(&self, id: TaskId) -> bool {
        self.reading.iter().any(|(_, ids)| ids.contains(&id))
    }

    /// The line of `v`: counts only, never a subject, a path or the note.
    pub(super) fn result_prompt(&self, id: TaskId) -> String {
        let task = (self.store()).and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let counts = task.and_then(TaskResult::read).map(|r| r.counts());
        let reading = ["", " \u{b7} reading\u{2026}"][usize::from(self.is_reading(id))];
        let counts = counts.unwrap_or_else(|| "none yet".to_owned());
        format!(
            "result #{}: {counts}{reading} \u{b7} u reads git again, e edits the note, Esc closes",
            id.0
        )
    }
}

impl App {
    /// `v`: the result line of the selected task, or the picked tile's.
    pub(super) fn open_result(&mut self) {
        if self.tiles_focused() {
            let Some(owner) = self.picked_tile().and_then(|t| t.task) else {
                return;
            };
            if let Some(board) = self.tasks.as_mut() {
                board.select(owner);
            }
        }
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        match (board.store(), board.selected_id()) {
            (None, _) => {
                self.notice =
                    Some([READING, READ_ONLY][usize::from(board.blocked().is_some())].to_owned())
            }
            (_, None) => self.notice = Some(NONE_SELECTED.to_owned()),
            (_, Some(id)) => board.mode = Mode::Result(id),
        }
    }

    pub(super) fn on_result_key(&mut self, id: TaskId, key: &KeyEvent, held: bool) -> Vec<Effect> {
        let plain = key.modifiers == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        match key.code {
            _ if ctrl_c => Vec::new(),
            KeyCode::Esc if plain => Vec::new(),
            KeyCode::Char('u' | 'e') if plain && held => self.keep(Mode::Result(id)),
            KeyCode::Char('u') if plain => self.reread(id),
            KeyCode::Char('e') if plain => self.edit_note(id),
            _ => {
                self.notice = (!held).then(|| KEYS.to_owned());
                self.keep(Mode::Result(id))
            }
        }
    }

    /// `u`: reads the facts of `id` again, unless one of the refusals holds.
    fn reread(&mut self, id: TaskId) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let task = board.and_then(|b| b.store()?.tasks.iter().find(|t| t.id == id));
        let refusal = match (board, task) {
            (Some(b), _) if b.saving => Some(SAVING.to_owned()),
            (Some(b), _) if b.cleaning.is_some_and(|c| c.2) => Some(cleanup::CLEANING.to_owned()),
            (Some(b), _) if b.is_reading(id) => {
                Some(format!("tasks: still reading {}", names(&[id])))
            }
            (_, None) => Some(GONE.to_owned()),
            (_, Some(t)) if t.branch.is_none() => Some(format!(
                "tasks: {} has no branch; its result is unchanged",
                names(&[id])
            )),
            _ => None,
        };
        let effects = match refusal {
            Some(line) => {
                self.notice = Some(line);
                Vec::new()
            }
            None => self.read_facts(&[id]),
        };
        self.keep(Mode::Result(id));
        effects
    }

    /// `e`: the note of `id` in a one-line field.
    fn edit_note(&mut self, id: TaskId) -> Vec<Effect> {
        let task = (self.tasks.as_ref()).and_then(|b| b.store()?.tasks.iter().find(|t| t.id == id));
        let Some(task) = task else {
            self.notice = Some(GONE.to_owned());
            return Vec::new();
        };
        let note = TaskResult::read(task).map(|r| r.note).unwrap_or_default();
        if let Some(board) = self.tasks.as_mut() {
            board.mode = Mode::Field(Edit::Note(id), Field::new(&note), true);
        }
        Vec::new()
    }

    /// The submitted note of `id`: saved cleaned and cut, empty clears it.
    pub(super) fn save_note(&mut self, id: TaskId, text: &str) -> Vec<Effect> {
        let (now, mut cut) = ((self.wall)(), false);
        let effects = self.change(id, |task| {
            let old = TaskResult::read(task).map(|r| r.note).unwrap_or_default();
            if old == clean_note(text).0 {
                return Err(NOTE_SAME);
            }
            cut = TaskResult::set_note(task, text, now);
            Ok(())
        });
        if cut && !effects.is_empty() {
            self.notice = Some(NOTE_CUT.to_owned());
        }
        effects
    }

    /// Asks the git thread for the facts of `ids`, one command for all.
    pub(super) fn read_facts(&mut self, ids: &[TaskId]) -> Vec<Effect> {
        let Some(board) = self.tasks.as_ref() else {
            return Vec::new();
        };
        let tasks = board.store().into_iter().flat_map(|s| &s.tasks);
        let probes: Vec<Probe> = tasks
            .filter(|t| ids.contains(&t.id))
            .filter_map(probe_of)
            .collect();
        if probes.is_empty() {
            return Vec::new();
        }
        self.board_seq += 1;
        let (seq, cwd) = (self.board_seq, board.cwd.clone());
        let read: Vec<TaskId> = probes.iter().map(|p| p.id).collect();
        if let Some(board) = self.tasks.as_mut() {
            board.reading.push((seq, read));
        }
        vec![Effect::TaskGit(TaskGitCmd::Facts { seq, cwd, probes })]
    }

    /// The facts the git thread read: saved into each task's result, which
    /// keeps its note. An answer nobody waits for changes nothing.
    pub(super) fn on_facts(
        &mut self,
        seq: u64,
        found: &[(TaskId, Option<ResultFacts>)],
    ) -> Vec<Effect> {
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        let Some(at) = board.reading.iter().position(|r| r.0 == seq) else {
            return Vec::new();
        };
        let (_, asked) = board.reading.remove(at);
        if board.saving {
            let (one, who) = (asked.len() == 1, names(&asked));
            self.notice = Some(if one {
                format!("tasks: {who}'s result was read while a save ran; v then u reads it again")
            } else {
                format!("tasks: {who} were read while a save ran; v then u reads each again")
            });
            return Vec::new();
        }
        let lost: Vec<TaskId> = (found.iter())
            .filter(|f| f.1.is_none())
            .map(|f| f.0)
            .collect();
        if !lost.is_empty() {
            let who = names(&lost);
            self.notice = Some(format!(
                "tasks: could not read the branch of {who}; its result is unchanged"
            ));
        }
        let read: Vec<_> = found
            .iter()
            .filter_map(|(id, f)| Some((*id, f.clone()?)))
            .collect();
        if read.is_empty() {
            return Vec::new();
        }
        self.save_with(move |store, now| {
            for (id, facts) in &read {
                if let Some(task) = store.tasks.iter_mut().find(|t| t.id == *id) {
                    TaskResult::capture(task, facts, now);
                }
            }
            Ok(None)
        })
    }
}
