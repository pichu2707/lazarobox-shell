//! The cleanup of a done task's worktree on the board (task-board S7): a
//! confirmation with the size and the state of the check, then one command
//! to the git thread that checks again and removes only when every rule
//! holds. Nothing is removed on a key other than an unmodified `y`.

use super::*;
use crate::core::{
    ai::chat::approval::ASK_ARM_DELAY,
    tasks::{
        cleanup::{Clean, Done, Verdict},
        stack,
    },
};

const NOT_DONE: &str = "tasks: cleanup is only for done tasks";
const NO_TREE: &str = "tasks: that task has no worktree";
const DECLINED: &str = "tasks: cleanup cancelled; the worktree and branch stay";
const STILL_CHECKING: &str = "tasks: still checking; press y again when the state shows";
const NO_RESULT: &str = "tasks: the cleanup ended without removing anything";
pub(super) const CLEANING: &str = "tasks: a cleanup is running; wait for it";

impl Board {
    /// The confirmation line: size, branch and what the last look found.
    pub(super) fn clean_prompt(&self, id: TaskId) -> String {
        let task = self
            .store()
            .and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let tree = task.and_then(|t| t.worktree.as_deref());
        let sized = tree.and_then(|w| self.sizes.iter().flatten().find(|(p, _)| p == w));
        let size = sized.map_or("calculating…".to_owned(), |(_, s)| s.label());
        let branch = task
            .and_then(|t| t.branch.as_deref())
            .unwrap_or("no branch");
        let seen = self.inspected.as_ref().filter(|(i, _)| *i == id);
        let n = id.0;
        // Only what holds in the state shown: no keys before the look is back,
        // and no `y removes` for a worktree that cannot be removed.
        match seen.map(|(_, v)| v) {
            None => format!("clean #{n}? checking… · {size} · {branch}"),
            Some(Verdict::Refuse(_)) => {
                let why = seen.map_or_else(String::new, |(_, v)| v.state());
                let why = why.strip_prefix("not removable: ").unwrap_or(&why);
                format!("#{n} cannot be removed: {why} · n dismisses this · {size} · {branch}")
            }
            Some(Verdict::Gone) => {
                format!("clean #{n}? y clears the record, n cancels · {size} · {branch}")
            }
            Some(verdict) => format!(
                "clean #{n}? y removes, n cancels · {size} · {branch} · {}",
                verdict.state()
            ),
        }
    }
}

impl App {
    /// Queues the offer of a cleanup for a task that becomes done: one that
    /// already is done is not offered anything again.
    pub(super) fn offer(&mut self, id: TaskId) {
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        let task = board
            .store()
            .and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let becoming =
            task.is_some_and(|t| board.tree_of(t).is_some() && t.state != TaskState::Done);
        if becoming && !board.offers.contains(&id) {
            board.offers.push_back(id);
        }
    }

    /// Opens the confirmation of the next queued offer, when nothing else has
    /// the board: one at a time, each after the last was answered. It waits
    /// while the chat has the keys, as `y` would not answer it, and while a number
    /// is typed.
    pub(crate) fn offer_next(&mut self) -> Vec<Effect> {
        if self.chat_has_keys() || self.board().is_some_and(Board::typing_number) {
            return Vec::new();
        }
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        let busy = board.saving || board.creating.is_some() || board.launching.is_some();
        if busy || board.cleaning.is_some() || !matches!(board.mode, Mode::Nav) {
            return Vec::new();
        }
        let next = loop {
            let Some(id) = board.offers.pop_front() else {
                return Vec::new();
            };
            let task = board
                .store()
                .and_then(|s| s.tasks.iter().find(|t| t.id == id));
            if task.is_some_and(|t| t.state == TaskState::Done && t.worktree.is_some()) {
                break id;
            }
        };
        // The answer to the last question is over: its notice stays behind.
        if self.notice.as_deref() == Some(DECLINED) {
            self.notice = None;
        }
        self.disarm_close();
        self.open_clean(next, true)
    }

    /// `c` on the selected task: the confirmation, or why there is none.
    pub(super) fn begin_clean(&mut self, id: TaskId) -> Vec<Effect> {
        let task = (self.tasks.as_ref())
            .and_then(|b| b.store())
            .and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let refusal = match task {
            Some(t) if t.state != TaskState::Done => Some(NOT_DONE),
            Some(t) if t.worktree.is_none() => Some(NO_TREE),
            Some(_) => None,
            None => Some(GONE),
        };
        match refusal {
            Some(line) => {
                self.notice = Some(line.to_owned());
                Vec::new()
            }
            None => self.open_clean(id, false),
        }
    }

    /// Shows the confirmation of `id` and asks the git thread to look. An
    /// `offer` the board opened itself takes no key for a moment: the key may
    /// have been typed for something else.
    fn open_clean(&mut self, id: TaskId, offer: bool) -> Vec<Effect> {
        let effects = self.clean_cmd(id, false);
        let armed = offer.then(|| self.now() + ASK_ARM_DELAY);
        if let Some(board) = self.tasks.as_mut() {
            board.mode = Mode::Clean(id, armed);
            board.inspected = None;
        }
        effects
    }

    /// The command that looks at the worktree of `id`, or removes it.
    fn clean_cmd(&mut self, id: TaskId, remove: bool) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let store = board.and_then(|b| b.store());
        let task = store.and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let (Some(board), Some(store), Some(task)) = (board, store, task) else {
            return Vec::new();
        };
        let Some(path) = task.worktree.clone() else {
            return Vec::new();
        };
        let (cwd, live) = (board.cwd.clone(), self.task_live(id, &path));
        let task = Clean {
            id,
            branch: task.branch.clone(),
            path: path.clone(),
            base: task.base.clone(),
            stacked: stack::stacked_base(store, id),
            dependents: stack::built_on(store, id),
        };
        self.board_seq += 1;
        let seq = self.board_seq;
        if let Some(board) = self.tasks.as_mut() {
            board.cleaning = Some((seq, id, remove));
        }
        if remove {
            self.removals.insert(seq, (id, cwd.clone(), path));
        }
        vec![Effect::TaskGit(TaskGitCmd::Cleanup {
            seq,
            cwd,
            task,
            live,
            remove,
        })]
    }

    /// Whether an agent of the task, or any pane, is inside `tree`.
    pub(crate) fn task_live(&self, id: TaskId, tree: &str) -> bool {
        let inside =
            |p: &PaneState| !p.is_ended() && p.effective_cwd().is_some_and(|c| c.starts_with(tree));
        self.running_pane(id).is_some() || self.panes.values().any(inside)
    }

    /// Only an unmodified `y` that is not a held key removes, and only once
    /// the look is back; any other key cancels. The git thread checks every
    /// rule again before it removes.
    pub(super) fn on_clean_key(
        &mut self,
        (id, armed): (TaskId, Option<Instant>),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        if held || (armed.is_some_and(|at| self.now() < at) && !ctrl_c) {
            self.notice = (!held).then(|| crate::app::run::JUST_OPENED.to_owned());
            return self.keep(Mode::Clean(id, armed));
        }
        // Why the question says it cannot be removed. A `y` then removes
        // nothing, even if that changed since: the screen never offered it.
        let mut refused = None;
        if (key.code, key.modifiers) == (KeyCode::Char('y'), KeyModifiers::NONE) {
            refused = (self.tasks.as_ref())
                .and_then(|b| b.inspected.as_ref())
                .filter(|(seen, verdict)| *seen == id && matches!(verdict, Verdict::Refuse(_)))
                .and_then(|(_, verdict)| verdict.refusal());
            // The facts read needs the branch the removal would delete.
            let looked = (self.tasks.as_ref()).is_some_and(|b| {
                b.inspected.as_ref().is_some_and(|i| i.0 == id) && !b.is_reading(id)
            });
            if !looked {
                self.notice = Some(STILL_CHECKING.to_owned());
                return self.keep(Mode::Clean(id, armed));
            }
            if refused.is_none() {
                return self.clean_cmd(id, true);
            }
        }
        if let Some(board) = self.tasks.as_mut() {
            board.cleaning = None;
        }
        self.notice = Some(refused.unwrap_or_else(|| DECLINED.to_owned()));
        Vec::new()
    }

    /// The answer of a look or of a removal. A look fills the confirmation
    /// that asked for it and says nothing else. A removal is told wherever the
    /// board is by now: the record is cleared when this board still has it.
    pub(super) fn on_cleaned(
        &mut self,
        seq: u64,
        id: TaskId,
        verdict: &Verdict,
        done: &Option<Done>,
    ) -> Vec<Effect> {
        let Some((_, cwd, path)) = self.removals.remove(&seq) else {
            let asked = |b: &&mut Board| b.cleaning == Some((seq, id, false));
            if let Some(board) = self.tasks.as_mut().filter(asked) {
                board.inspected = Some((id, verdict.clone()));
            }
            return Vec::new();
        };
        if let Some(board) =
            (self.tasks.as_mut()).filter(|b| b.cleaning.is_some_and(|c| c.0 == seq))
        {
            board.cleaning = None;
        }
        let record = self.tasks.as_ref().and_then(|b| {
            let task = b.store()?.tasks.iter().find(|t| t.id == id)?;
            let same = b.cwd == cwd && task.worktree.as_deref() == Some(path.as_str());
            same.then(|| task.branch.clone().unwrap_or_default())
        });
        let branch = record
            .as_deref()
            .map(|b| format!(" {b}"))
            .unwrap_or_default();
        let (line, keep_branch) = match (verdict, done) {
            (Verdict::Remove { .. }, Some(Done::Removed)) => (
                format!("tasks: removed #{}'s worktree and branch{branch}", id.0),
                false,
            ),
            (Verdict::Remove { .. }, Some(Done::BranchKept(why))) => (
                format!(
                    "tasks: removed #{}'s worktree; branch{branch} kept: {why}",
                    id.0
                ),
                true,
            ),
            (Verdict::Gone, _) => (
                format!("tasks: #{}'s worktree was already gone", id.0),
                false,
            ),
            _ => {
                self.notice = Some(verdict.refusal().unwrap_or_else(|| NO_RESULT.to_owned()));
                return Vec::new();
            }
        };
        let Some(board) = self.tasks.as_mut().filter(|_| record.is_some()) else {
            self.notice = Some(format!("{line}; open /tasks to clear its record"));
            return Vec::new();
        };
        board.recording = Some(format!(
            "tasks: #{}'s worktree is gone but its record stays; press c on it",
            id.0
        ));
        let effects = self.change(id, move |task| {
            (task.worktree, task.base) = (None, None);
            task.extra.remove("start");
            task.extra.remove(stack::STACKED_ON);
            task.branch = task.branch.take().filter(|_| keep_branch);
            Ok(())
        });
        self.notice = Some(line);
        effects
    }
}
