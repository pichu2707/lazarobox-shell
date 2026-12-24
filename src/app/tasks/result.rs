//! The result of a task on the board (task-deps D3): its facts are read from
//! git once the task is done, `v` shows them as counts, `u` reads them again
//! and `e` edits the note. Result text is data: it is never in a notice.

use super::{merge::probe_of, *};
use crate::core::tasks::{
    launch::{FactsOutcome, Probe},
    result::{Rendered, Source, TaskResult, clean_note, clock, render_block, render_line},
};

const KEYS: &str = "tasks: u reads git again, e edits the note, Esc closes";
const NOTE_SAME: &str = "tasks: result note unchanged";
const UNREADABLE: &str = "tasks: the result in the file cannot be read; it was left as it is";
const NOTE_CUT: &str = "tasks: result note cut to 500 characters";
const REPEATED: &str =
    "tasks: those results were already sent to this agent; h again sends them again";
const NO_RESULTS: &str = "blockers have no result yet; v then u reads one";
const NO_TASK: &str = "tasks: that agent was not launched for a task";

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

/// What the board says when it closes before these results were saved.
pub(super) fn no_result_line(ids: &[TaskId]) -> String {
    let verb = ["has", "have"][usize::from(ids.len() > 1)];
    format!(
        "tasks: {} {verb} no result yet; v then u reads it",
        names(ids)
    )
}

/// The unknown keys of a result that did not fit: said with ids only.
fn dropped_line(ids: &[TaskId]) -> String {
    format!(
        "tasks: some unknown keys of the result of {} were too big to keep and were dropped",
        names(ids)
    )
}

impl Board {
    /// Whether the facts of `id` are being read.
    pub(super) fn is_reading(&self, id: TaskId) -> bool {
        self.reading.iter().any(|(_, ids)| ids.contains(&id))
    }

    /// The line of `v`: counts only, never a subject, a path or the note.
    pub(super) fn result_prompt(&self, id: TaskId) -> String {
        let task = (self.store()).and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let counts = task.and_then(TaskResult::read).map(|r| match r.counts() {
            // A read that found nothing is still a read.
            c if c == "empty" && r.captured > 0 => {
                format!("nothing changed (read {})", clock(r.captured))
            }
            c => c,
        });
        let reading = ["", " \u{b7} reading\u{2026}"][usize::from(self.is_reading(id))];
        let counts = counts.unwrap_or_else(|| "none yet".to_owned());
        let keys = if self.plain { plain::RESULT_KEYS } else { KEYS };
        let keys = keys.trim_start_matches("tasks: ");
        format!("result #{}: {counts}{reading} \u{b7} {keys}", id.0)
    }
}

/// What `h` hands over: the results of the done blockers of `owner` that have
/// one, as a block for a chat or a line for a terminal agent, and the ids they
/// came from; or the notice that says why there is nothing.
fn handoff(store: &Store, owner: TaskId, line: bool) -> Result<Rendered, String> {
    let Some(task) = store.tasks.iter().find(|t| t.id == owner) else {
        return Err(GONE.to_owned());
    };
    if task.blocked_by.is_empty() {
        return Err(format!("tasks: #{} waits on no task; b sets one", owner.0));
    }
    let blockers = task.blocked_by.iter();
    let blockers = blockers.filter_map(|id| store.tasks.iter().find(|t| t.id == *id));
    let done = blockers.filter(|t| t.state == TaskState::Done);
    let found: Vec<(&Task, TaskResult)> = done
        .filter_map(|t| TaskResult::read(t).map(|r| (t, r)))
        .collect();
    if found.is_empty() {
        return Err(format!("tasks: #{}'s {}", owner.0, NO_RESULTS));
    }
    let sources: Vec<Source> = (found.iter())
        .map(|(t, result)| Source {
            id: t.id,
            title: &t.title,
            result,
        })
        .collect();
    Ok(if line {
        render_line(&sources)
    } else {
        render_block(&sources)
    })
}

/// What did not fit, with the ids kept: said in the notice, never silent.
fn left_out_note(r: &Rendered) -> String {
    let mut parts = Vec::new();
    if r.left_out > 0 {
        parts.push(format!("{} not shown", r.left_out));
    }
    if r.cut {
        parts.push(format!(
            "cut at {} characters",
            crate::core::tasks::field::CAP
        ));
    }
    if parts.is_empty() {
        return String::new();
    }
    format!(" \u{b7} {} kept, {}", names(&r.kept), parts.join(", "))
}

impl App {
    /// `h` on a picked tile: the results of its task's done blockers go to a
    /// chat through its own send, or fill the input line of a terminal agent,
    /// which only the user's Enter sends. Every refusal says why.
    pub(super) fn hand_over(&mut self) -> Vec<Effect> {
        if !self.tiles_focused() {
            self.notice = Some(PICK_A_TILE.to_owned());
            return Vec::new();
        }
        let Some(tile) = self.tile_to_write() else {
            return Vec::new();
        };
        let Some(owner) = tile.task else {
            self.notice = Some(self.no_task_line(tile.key.pane(), NO_TASK).to_owned());
            return Vec::new();
        };
        let store = self
            .tasks
            .as_ref()
            .map(|b| (b.store(), b.blocked().is_some()));
        let made = match (refuses_text(&tile), store) {
            (Some(line), _) => Err(line.to_owned()),
            (None, Some((Some(store), _))) => {
                let made = handoff(store, owner, tile.term.is_some());
                made.map_err(|why| self.plain_words(why))
            }
            (None, Some((None, read_only))) => {
                Err([READING, READ_ONLY][usize::from(read_only)].to_owned())
            }
            (None, None) => return Vec::new(),
        };
        let rendered = match made {
            Ok(made) => made,
            Err(line) => {
                self.notice = Some(line);
                return Vec::new();
            }
        };
        let what = match rendered.kept.as_slice() {
            [one] => format!("{}'s result", names(&[*one])),
            many => format!("the results of {}", names(many)),
        };
        if let Some(program) = tile.term {
            let aim = Aim {
                key: tile.key,
                label: format!("to {}: ", tile.called()),
                title: tile.called(),
            };
            if let Some(board) = self.tasks.as_mut() {
                board.mode = Mode::Input(aim, Field::new(&rendered.text), true);
            }
            self.notice = Some(format!(
                "tasks: lazarobox cannot mask secrets or personal data in this line for {program}; Enter sends, Esc cancels{}",
                left_out_note(&rendered)
            ));
            return Vec::new();
        }
        // The same results to the same chat: the first repeat only warns.
        if let Some(board) = self.tasks.as_mut() {
            let same = |h: &(AgentKey, String, bool)| h.0 == tile.key && h.1 == rendered.text;
            if let Some(last) = board.handed.as_mut().filter(|h| same(h) && !h.2) {
                last.2 = true;
                self.notice = Some(REPEATED.to_owned());
                return Vec::new();
            }
        }
        // A chat that queues the text says so, and that notice stays.
        self.notice = None;
        let result = self.send_to_chat(tile.key.pane(), &tile.called(), &rendered.text);
        if result.is_ok() {
            // Sent or queued: either way the results are on their way.
            if let Some(board) = self.tasks.as_mut() {
                board.handed = Some((tile.key, rendered.text.clone(), false));
            }
        }
        match result {
            Ok(effects) if !effects.iter().any(|e| matches!(e, Effect::ChatSend { .. })) => {
                self.notice.get_or_insert_with(|| NOT_SENT.to_owned());
                effects
            }
            Ok(effects) => {
                let sent = format!(
                    "tasks: sent {what} to {}{}",
                    tile.called(),
                    left_out_note(&rendered)
                );
                self.notice = Some(match self.notice.take() {
                    Some(other) => join_notices(&sent, &other),
                    None => sent,
                });
                effects
            }
            Err(line) => {
                self.notice = Some(line.to_owned());
                Vec::new()
            }
        }
    }

    /// `v`: the result line of the selected task, or the picked tile's.
    pub(super) fn open_result(&mut self) {
        if self.tiles_focused() {
            let Some(tile) = self.picked_tile() else {
                return;
            };
            let Some(owner) = tile.task else {
                self.notice = Some(self.no_task_line(tile.key.pane(), NO_TASK).to_owned());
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
                let keys = match self.on_plain() {
                    true => format!("tasks: {}", plain::RESULT_KEYS),
                    false => KEYS.to_owned(),
                };
                self.notice = (!held).then_some(keys);
                self.keep(Mode::Result(id))
            }
        }
    }

    /// `u`: reads the facts of `id` again, unless one of the refusals holds.
    fn reread(&mut self, id: TaskId) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let task = board.and_then(|b| b.store()?.tasks.iter().find(|t| t.id == id));
        let refusal = match (board, task) {
            (Some(b), _) if b.plain => Some(plain::NOTHING_TO_READ.to_owned()),
            (Some(b), _) if b.saving => Some(SAVING.to_owned()),
            (Some(b), _) if b.cleaning.is_some_and(|c| c.1 == id) => {
                Some(cleanup::CLEANING.to_owned())
            }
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
        let (mut cut, mut dropped) = (false, false);
        let effects = self.change(id, |task| {
            if TaskResult::unreadable(task) {
                return Err(UNREADABLE);
            }
            let old = TaskResult::read(task).map(|r| r.note).unwrap_or_default();
            if old == clean_note(text).0 {
                return Err(NOTE_SAME);
            }
            let set = TaskResult::set_note(task, text).unwrap_or_default();
            (cut, dropped) = (set.cut, !set.dropped.is_empty());
            Ok(())
        });
        if !effects.is_empty() {
            if cut {
                self.say_too(NOTE_CUT.to_owned());
            }
            if dropped {
                self.say_too(dropped_line(&[id]));
            }
        }
        effects
    }

    /// Asks the git thread for the facts of `ids`, one command for all. A task
    /// whose cleanup is asked about or running is not read (the read needs its
    /// branch as it is) and the notice names it.
    pub(super) fn read_facts(&mut self, ids: &[TaskId]) -> Vec<Effect> {
        let Some(board) = self.tasks.as_ref() else {
            return Vec::new();
        };
        let cleaning = board.cleaning.map(|c| c.1);
        let tasks = board.store().into_iter().flat_map(|s| &s.tasks);
        let asked: Vec<&Task> = tasks.filter(|t| ids.contains(&t.id)).collect();
        let skipped: Vec<TaskId> = (asked.iter())
            .filter(|t| cleaning == Some(t.id))
            .map(|t| t.id)
            .collect();
        let probes: Vec<Probe> = (asked.into_iter())
            .filter(|t| cleaning != Some(t.id))
            .filter_map(probe_of)
            .collect();
        let cwd = board.cwd.clone();
        if !skipped.is_empty() {
            let verb = ["is", "are"][usize::from(skipped.len() > 1)];
            let who = names(&skipped);
            self.say_too(format!(
                "tasks: {who} {verb} being cleaned up; the result was not read"
            ));
        }
        if probes.is_empty() {
            return Vec::new();
        }
        self.board_seq += 1;
        let seq = self.board_seq;
        let read: Vec<TaskId> = probes.iter().map(|p| p.id).collect();
        if let Some(board) = self.tasks.as_mut() {
            board.reading.push((seq, read));
        }
        vec![Effect::TaskGit(TaskGitCmd::Facts { seq, cwd, probes })]
    }

    /// The facts the git thread read. They are saved into each task's result,
    /// which keeps its note, as soon as no save runs; an answer nobody waits
    /// for changes nothing.
    pub(super) fn on_facts(&mut self, seq: u64, found: &[(TaskId, FactsOutcome)]) -> Vec<Effect> {
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        let Some(at) = board.reading.iter().position(|r| r.0 == seq) else {
            return Vec::new();
        };
        board.reading.remove(at);
        let ids = |wanted: &FactsOutcome| -> Vec<TaskId> {
            let hit = found
                .iter()
                .filter(|f| std::mem::discriminant(&f.1) == std::mem::discriminant(wanted));
            hit.map(|f| f.0).collect()
        };
        let (late, unread) = (ids(&FactsOutcome::Late), ids(&FactsOutcome::Unread));
        let mut lines = Vec::new();
        if !late.is_empty() {
            lines.push(format!(
                "tasks: reading {}'s branch took too long",
                names(&late)
            ));
        }
        if !unread.is_empty() {
            let who = names(&unread);
            lines.push(format!(
                "tasks: could not read the branch of {who}; its result is unchanged"
            ));
        }
        for line in lines {
            self.say_too(line);
        }
        for (id, outcome) in found {
            if let (FactsOutcome::Read(facts), Some(board)) = (outcome, self.tasks.as_mut()) {
                board.held.retain(|h| h.0 != *id);
                board.held.push((*id, facts.clone()));
            }
        }
        self.apply_held()
    }

    /// Saves the facts held, unless a save runs (the next answer of the file
    /// does it). A result the file holds but cannot be read is left alone. The
    /// facts stay in the save's hands until it is answered `Saved`: any other
    /// answer puts them back among the held.
    pub(super) fn apply_held(&mut self) -> Vec<Effect> {
        let Some(board) = self
            .tasks
            .as_mut()
            .filter(|b| !b.saving && !b.held.is_empty())
        else {
            return Vec::new();
        };
        let mut held = std::mem::take(&mut board.held);
        let store = board.store().cloned().unwrap_or_else(Store::empty);
        let bad = |id: &TaskId| {
            store
                .tasks
                .iter()
                .any(|t| t.id == *id && TaskResult::unreadable(t))
        };
        let unreadable: Vec<TaskId> = held.iter().map(|h| h.0).filter(bad).collect();
        held.retain(|h| !unreadable.contains(&h.0));
        if !unreadable.is_empty() {
            let who = names(&unreadable);
            self.say_too(format!(
                "tasks: {who}'s result in the file cannot be read; it was left as it is"
            ));
        }
        if held.is_empty() {
            return Vec::new();
        }
        let sending = held.clone();
        let mut dropped = Vec::new();
        let effects = self.save_with(|store, now| {
            for (id, facts) in &held {
                if let Some(task) = store.tasks.iter_mut().find(|t| t.id == *id) {
                    let kept = TaskResult::capture(task, facts, now);
                    if kept.is_some_and(|names| !names.is_empty()) {
                        dropped.push(*id);
                    }
                }
            }
            Ok(None)
        });
        if let Some(board) = self.tasks.as_mut() {
            if effects.is_empty() {
                // Nothing was sent: the facts wait for the next chance.
                board.hold_again(sending);
            } else {
                board.writing = sending;
            }
        }
        if !dropped.is_empty() && !effects.is_empty() {
            self.say_too(dropped_line(&dropped));
        }
        effects
    }
}
