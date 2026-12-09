//! The cleanup of a done task's worktree on the board (task-board S7): a
//! confirmation with the size and the state of the check, then one command
//! to the git thread that checks again and removes only when every rule
//! holds. Nothing is removed on a key other than an unmodified `y`.

use super::*;
use crate::core::tasks::cleanup::{Clean, Done, Verdict};

const NOT_DONE: &str = "tasks: cleanup is only for done tasks";
const NO_TREE: &str = "tasks: that task has no worktree";
const DECLINED: &str = "tasks: cleanup cancelled; the worktree and branch stay";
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
        let state = seen.map_or("checking…".to_owned(), |(_, v)| v.state());
        format!(
            "clean #{}? {size} · {branch} · {state} · y removes, any other key cancels",
            id.0
        )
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
        let becoming = task.is_some_and(|t| t.worktree.is_some() && t.state != TaskState::Done);
        if becoming && !board.offers.contains(&id) {
            board.offers.push_back(id);
        }
    }

    /// Opens the confirmation of the next queued offer, when nothing else has
    /// the board: one at a time, each after the last was answered.
    pub(super) fn offer_next(&mut self) -> Vec<Effect> {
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
        self.open_clean(next)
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
            None => self.open_clean(id),
        }
    }

    /// Shows the confirmation of `id` and asks the git thread to look.
    fn open_clean(&mut self, id: TaskId) -> Vec<Effect> {
        let effects = self.clean_cmd(id, false);
        if let Some(board) = self.tasks.as_mut() {
            board.mode = Mode::Clean(id);
            board.inspected = None;
        }
        effects
    }

    /// The command that looks at the worktree of `id`, or removes it.
    fn clean_cmd(&mut self, id: TaskId, remove: bool) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let task = board.and_then(|b| b.store()?.tasks.iter().find(|t| t.id == id));
        let (Some(board), Some(task)) = (board, task) else {
            return Vec::new();
        };
        let Some(path) = task.worktree.clone() else {
            return Vec::new();
        };
        let (cwd, live) = (board.cwd.clone(), self.task_live(id, &path));
        let task = Clean {
            id,
            branch: task.branch.clone(),
            path,
            base: task.base.clone(),
        };
        self.board_seq += 1;
        let seq = self.board_seq;
        if let Some(board) = self.tasks.as_mut() {
            board.cleaning = Some((seq, id, remove));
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
    fn task_live(&self, id: TaskId, tree: &str) -> bool {
        let inside = |p: &PaneState| p.effective_cwd().is_some_and(|c| c.starts_with(tree));
        self.live_pane(id).is_some() || self.panes.values().any(inside)
    }

    /// Only an unmodified `y` that is not a held key removes; any other key
    /// cancels. The git thread checks every rule again before it removes.
    pub(super) fn on_clean_key(&mut self, id: TaskId, key: &KeyEvent, held: bool) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Clean(id));
        }
        if (key.code, key.modifiers) == (KeyCode::Char('y'), KeyModifiers::NONE) {
            return self.clean_cmd(id, true);
        }
        if let Some(board) = self.tasks.as_mut() {
            board.cleaning = None;
        }
        self.notice = Some(DECLINED.to_owned());
        Vec::new()
    }

    /// The answer of a look or of a removal. A look fills the confirmation; a
    /// removal clears the record of what is gone, or says why nothing was.
    pub(super) fn on_cleaned(
        &mut self,
        seq: u64,
        id: TaskId,
        verdict: &Verdict,
        done: &Option<Done>,
    ) -> Vec<Effect> {
        let Some(board) = self.tasks.as_mut() else {
            let gone = format!(
                "tasks: #{}'s worktree is gone; open /tasks to clear its record",
                id.0
            );
            let removed = done.is_some() || *verdict == Verdict::Gone;
            self.notice = verdict.refusal().or(removed.then_some(gone));
            return Vec::new();
        };
        let Some((_, _, removing)) = board.cleaning.filter(|c| c.0 == seq && c.1 == id) else {
            return Vec::new();
        };
        if !removing {
            board.inspected = Some((id, verdict.clone()));
            return Vec::new();
        }
        board.cleaning = None;
        let branch = (board.store())
            .and_then(|s| s.tasks.iter().find(|t| t.id == id))
            .and_then(|t| t.branch.clone())
            .unwrap_or_default();
        let (line, keep_branch) = match (verdict, done) {
            (Verdict::Remove { .. }, Some(Done::Removed)) => (
                format!("tasks: removed #{}'s worktree and branch {branch}", id.0),
                false,
            ),
            (Verdict::Remove { .. }, Some(Done::BranchKept(why))) => (
                format!(
                    "tasks: removed #{}'s worktree; branch {branch} kept: {why}",
                    id.0
                ),
                true,
            ),
            (Verdict::Gone, _) => (
                format!(
                    "tasks: #{}'s worktree was already gone; record cleared",
                    id.0
                ),
                false,
            ),
            _ => {
                self.notice = verdict.refusal();
                return self.offer_next();
            }
        };
        board.recording = Some(format!(
            "tasks: #{}'s worktree is gone but its record stays; press c on it",
            id.0
        ));
        let effects = self.change(id, move |task| {
            (task.worktree, task.base) = (None, None);
            task.extra.remove("start");
            task.branch = task.branch.take().filter(|_| keep_branch);
            Ok(())
        });
        self.notice = Some(line);
        effects
    }
}
