//! The merge check on the board (task-board S6): asked when the board opens
//! and with `R`, answered once by the git thread. A task moves forward only,
//! as one save at the `rev` the board read. Nothing polls.

use super::*;
use crate::core::tasks::{
    launch::Probe,
    merge::{self, Found, Verdict},
};

const RUNNING: &str = "tasks: a merge check is already running";
const NO_BRANCH: &str = "tasks: no task has a branch to check";
const UNREAD: &str = "tasks: could not read the merge state; nothing changed";
const BUSY: &str = "tasks: the merge state was read while a save ran; press R again";

impl App {
    /// Asks the git thread what the branches say about their merge. `manual`
    /// is `R`: it answers every refusal and an empty result; the check at
    /// open stays quiet when there is nothing to say.
    pub(super) fn check_merge(&mut self, manual: bool) -> Vec<Effect> {
        let Some(board) = self.tasks.as_ref() else {
            return Vec::new();
        };
        let here = board.not_here('R');
        if here.is_some() {
            self.notice = here.filter(|_| manual).or(self.notice.take());
            return Vec::new();
        }
        let refusal = match board.store() {
            _ if board.checking.is_some() => Some(RUNNING),
            None if board.blocked().is_some() => Some(READ_ONLY),
            None => Some(READING),
            Some(_) => None,
        };
        let probes: Vec<Probe> = (board.store().iter().flat_map(|s| &s.tasks))
            .filter_map(probe_of)
            .collect();
        let refusal = refusal.or((probes.is_empty() && manual).then_some(NO_BRANCH));
        if refusal.is_some() || probes.is_empty() {
            if let Some(line) = refusal.filter(|_| manual) {
                self.notice = Some(line.to_owned());
            }
            return Vec::new();
        }
        self.board_seq += 1;
        let (seq, cwd) = (self.board_seq, board.cwd.clone());
        if let Some(board) = self.tasks.as_mut() {
            board.checking = Some((seq, manual));
        }
        vec![Effect::TaskGit(TaskGitCmd::Merge { seq, cwd, probes })]
    }

    /// The answer of the check: the moves it found, saved at the board's
    /// `rev`; a notice for anything the user should know. An answer for a
    /// board that is gone or another check changes nothing.
    pub(super) fn on_merged(&mut self, seq: u64, found: &[(TaskId, Found)]) -> Vec<Effect> {
        let board = self.tasks.as_mut();
        let Some(board) = board.filter(|b| b.checking.map(|c| c.0) == Some(seq)) else {
            return Vec::new();
        };
        let manual = board.checking.take().is_some_and(|c| c.1);
        // Whatever this check says, the help of the last one is stale.
        board.finish.clear();
        let Some(store) = board.store().cloned() else {
            return Vec::new();
        };
        if board.saving {
            self.notice = Some(BUSY.to_owned());
            return Vec::new();
        }
        if found.iter().all(|(_, f)| *f == Found::Unread) {
            self.notice = Some(UNREAD.to_owned());
            return Vec::new();
        }
        let home = self.home.as_deref().and_then(|h| h.to_str());
        let finish: Vec<(TaskId, (String, String))> = (found.iter())
            .filter_map(|(id, f)| {
                let task = store.tasks.iter().find(|t| t.id == *id)?;
                let (branch, project) = merge::finish_branch(task, f)?;
                Some((*id, (branch, merge::shell_project(&project, home))))
            })
            .collect();
        if let Some(board) = self.tasks.as_mut() {
            board.finish = finish;
        }
        let verdicts: Vec<(TaskId, Verdict)> = found
            .iter()
            .filter_map(|(id, f)| {
                let task = store.tasks.iter().find(|t| t.id == *id)?;
                Some((*id, merge::verdict(task, f)))
            })
            .collect();
        let unread = found.iter().filter(|(_, f)| *f == Found::Unread).count();
        let line = summary(&verdicts, unread, manual, merge::elsewhere_line(found));
        let changes: Vec<_> = verdicts.into_iter().filter(|(_, v)| v.changes()).collect();
        let effects = if changes.is_empty() {
            Vec::new()
        } else {
            if let Some(board) = self.tasks.as_mut() {
                board.merge_line.clone_from(&line);
            }
            self.apply_verdicts(changes)
        };
        self.notice = line.or(self.notice.take());
        effects
    }

    /// Saves what the verdicts change, as one save, and offers the cleanup of
    /// each task that becomes done.
    pub(super) fn apply_verdicts(&mut self, changes: Vec<(TaskId, Verdict)>) -> Vec<Effect> {
        for (id, _) in changes
            .iter()
            .filter(|(_, v)| v.state == Some(TaskState::Done))
        {
            self.offer(*id);
        }
        self.save_with(move |store, now| {
            for (id, verdict) in &changes {
                if let Some(task) = store.tasks.iter_mut().find(|t| t.id == *id) {
                    merge::apply(task, verdict);
                    task.updated = now;
                }
            }
            Ok(None)
        })
    }
}

/// The branch of `task` the git thread is asked about, with where it started.
pub(super) fn probe_of(task: &Task) -> Option<Probe> {
    let start = task.extra.get("start").and_then(Value::as_str);
    Some(Probe {
        id: task.id,
        branch: task.branch.clone()?,
        base: task.base.clone(),
        start: start.map(str::to_owned),
    })
}

/// What the check says, without a title: ids and states only. Quiet when
/// nothing moved and the user did not ask.
fn summary(
    verdicts: &[(TaskId, Verdict)],
    unread: usize,
    manual: bool,
    elsewhere: Option<String>,
) -> Option<String> {
    let moved: Vec<String> = (verdicts.iter())
        .filter_map(|(id, v)| Some(format!("#{} to {}", id.0, v.state?.label())))
        .collect();
    let closed: Vec<String> = (verdicts.iter())
        .filter(|(_, v)| v.closed)
        .map(|(id, _)| format!("#{}", id.0))
        .collect();
    let mut parts = Vec::new();
    if !moved.is_empty() {
        parts.push(format!("moving {}", moved.join(", ")));
    }
    if !closed.is_empty() {
        let ids = closed.join(", ");
        parts.push(format!("the PR of {ids} was closed without merging"));
    }
    // A merge into another branch is always told, with the base it was read against.
    parts.extend(elsewhere);
    if parts.is_empty() && !manual {
        return None;
    }
    if parts.is_empty() {
        parts.push("nothing to move".to_owned());
    }
    if unread > 0 {
        parts.push(format!("{unread} could not be read"));
    }
    if verdicts.iter().any(|(_, v)| v.local) {
        parts.push("as of the last fetch".to_owned());
    }
    Some(format!("tasks: {}", parts.join(" · ")))
}
